using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using Unity.Jobs.LowLevel.Unsafe;
using UnityEngine;

namespace Unbound.Runtime.Jobs
{
    /// <summary>What CreateJobReflectionData returns a pointer to: the job type and its function.</summary>
    internal sealed class JobReflection
    {
        public Type Wrapper;
        public Type User;
        public Delegate Execute;
        public JobSystem.Invoker Invoke;
        public JobLayout Layout;
        /// <summary>The name in Unity's messages: <c>Namespace.Outer:Inner</c>.</summary>
        public string Name;
        public int Size;
        public JobLayout.Container DeferredListContainer;
    }

    /// <summary>A scheduled job, a combination of dependencies, until it is synced. Its native side
    /// (<see cref="Id"/>, crates/unbound-jobs) runs it; its callbacks get <see cref="Self"/>.</summary>
    internal sealed unsafe class JobRecord
    {
        /// <summary>The native job's handle (<c>JobHandle.jobGroup</c>), 0 until it is scheduled.</summary>
        public ulong Id;
        public GCHandle Self;
        public string Name;
        public JobReflection Reflection;
        public byte* Data;
        public int DataCapacity;
        public IntPtr AdditionalData;
        public IntPtr BufferRangePatchData;
        public readonly List<JobRecord> Dependencies = new List<JobRecord>(2);
        internal int RefCount;
        internal long DepVisitStamp;
        /// Per-call deduplication stamp for <see cref="JobSystem.Combine"/> (owned by <c>s_RecordsLock</c>).
        internal uint CombineVisitStamp;
        /// <summary>Linear dependency chain identity and 0-based position along that chain.
        /// At most one child extends a parent's chain (via <see cref="ChainContinued"/>), so
        /// two unsynced records sharing a non-zero <see cref="ChainId"/> are ordered iff
        /// <c>ancestor.ChainDepth &lt;= descendant.ChainDepth</c>.</summary>
        internal long ChainId;
        internal int ChainDepth;
        internal int ChainContinued;
        /// <summary>The job's ranges (parallel jobs): a JobRanges, then per job index its element
        /// range, then per job index the next batch it will take.</summary>
        public JobRanges* Ranges;
        public int Participants = 1;
        public bool Parallel;
        public bool Transform;
        public bool TransformReadOnly;
        public bool NeedsPrepare;
        public bool Done => JobSystem.IsDone(this);
        internal int m_SyncState;
        public bool Synced => Volatile.Read(ref m_SyncState) == 2;
        internal bool InBeforeStart;
        /// <summary>Preparing it threw: its participants do nothing.</summary>
        public bool PrepareFailed;
        public readonly List<Safety.Node> Nodes = new List<Safety.Node>(8);
        public readonly List<Safety.Shadow> Shadows = new List<Safety.Shadow>(8);
        /// <summary>Containers to deallocate after the job ([DeallocateOnJobCompletion]).</summary>
        public readonly List<(IntPtr Buffer, Allocator Allocator, AtomicSafetyHandle Safety)> Deallocations = new List<(IntPtr, Allocator, AtomicSafetyHandle)>();
        public Action OnFinished;
        /// <summary>Main-thread work due before the job starts, run once when it is flushed or run
        /// (a particle job's copy of its system's particles, see <see cref="JobSystem.SetBeforeStart"/>).</summary>
        public Action BeforeStart;
        /// <summary>Set once the job's data and ranges are final (deferred arrays and lengths read).</summary>
        public int Prepared;
        /// <summary>The list whose length a deferred parallel-for job iterates (its UnsafeList).</summary>
        public void* DeferredList;
        public int DeferredBatchSize;

        public JobHandle Handle => new JobHandle { jobGroup = Id, version = 1 };
    }

    /// <summary>
    /// Unity's job system: jobs scheduled from the main thread wait in a batch until
    /// ScheduleBatchedJobs (or Complete/IsCompleted) flushes it, then run on the job workers in
    /// dependency order; Complete runs what it waits for on the calling thread when no worker has
    /// started it. The scheduling and the workers are native (crates/unbound-jobs, through
    /// <see cref="JobsApi"/>); this side holds the jobs' data, ranges and safety state. Parallel-for
    /// jobs split into batches the participants take and steal. The safety system's state of a job
    /// is released when it is synced (Complete).
    /// </summary>
    internal static unsafe partial class JobSystem
    {
        internal delegate void Invoker(Delegate function, IntPtr data, IntPtr additional, IntPtr bufferRangePatchData, IntPtr ranges, int jobIndex);

        static readonly object s_RecordsLock = new object();
        // Direct slot-indexed table keyed by native handle low-32 (slot + 1), avoiding Dictionary hashing/probing.
        static JobRecord[] s_Slots = new JobRecord[256];
        static int s_MaxSlotUsed;
        static int s_ActiveRecordCount;
        static readonly object s_RecordPoolLock = new object();
        static readonly Stack<JobRecord> s_RecordPool = new Stack<JobRecord>(128);
        const int MaxPooledRecords = 8192;
        const int CombineSmallThreshold = 64;
        const int MaxPooledCombineRecords = 64;
        static readonly object s_CombineRecordPoolLock = new object();
        static readonly Stack<JobRecord> s_CombineRecordPool = new Stack<JobRecord>(16);
        static uint s_CombineVisitStamp;
        static readonly List<JobRecord> s_ReclaimScratch = new List<JobRecord>();
        static int s_PendingTransformJobs;
        static long s_NextChainId;
        [ThreadStatic] static Stack<JobRecord> t_MainRecordPool;
        [ThreadStatic] static Stack<JobRecord> t_MainCombineRecordPool;
        [ThreadStatic] static List<JobRecord> t_CombineScratch;
        [ThreadStatic] static ulong[] t_CombineIdScratch;
        [ThreadStatic] static List<JobHandle> t_PendingTransforms;
        [ThreadStatic] static bool t_SyncingTransforms;
        [ThreadStatic] static bool t_RunningBeforeStart;

        /// <summary>The logical processors (SystemInfo.processorCount), as the workers count them.</summary>
        internal static int ProcessorCount => s_Api != null ? s_CachedProcessorCount : Math.Max(1, Environment.ProcessorCount);

        /// <summary>Unity's worker count: one per core but the main thread's.</summary>
        internal static int MaximumWorkers => s_Api != null ? s_CachedMaximumWorkers : Math.Max(1, Environment.ProcessorCount - 1);

        /// <summary>Thread indices: the main thread (0), the workers, and Unity's four background workers.</summary>
        internal static int ThreadIndexCount => MaximumWorkers + 5;

        internal static int ActiveWorkers
        {
            get => s_Api != null ? Api->WorkerCount() : 0;
            set
            {
                if (s_Api != null) Api->SetWorkerCount(value);
            }
        }

        [ThreadStatic] static JobRecord t_Executing;
        [ThreadStatic] static int t_ThreadIndex;
        [ThreadStatic] static Safety.TempScope t_JobScope;
        [ThreadStatic] static Safety.TempScope t_RootJobScope;
        [ThreadStatic] static Stack<Safety.TempScope> t_FreeJobScopes;

        internal static bool IsExecutingJob
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => MainThreadCheck.t_JobDepth > 0;
        }

        internal static AnimationJobScope AnimationJob() => new AnimationJobScope(Compat.MainThreadContextsMeasured);

        internal readonly ref struct AnimationJobScope
        {
            readonly bool m_Entered;
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal AnimationJobScope(bool entered)
            {
                m_Entered = entered;
                if (entered) MainThreadCheck.EnterJob();
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public void Dispose() { if (m_Entered) MainThreadCheck.ExitJob(); }
        }
        internal static int ThreadIndex => t_Executing != null ? t_ThreadIndex : 0;

        /// <summary>The temp memory scope of the job executing on this thread.</summary>
        internal static Safety.TempScope CurrentTempScope => t_Executing != null ? t_JobScope : null;

        // ------------------------------------------------------------------ reflection data

        internal static IntPtr CreateReflectionData(Type wrapperJobType, Type userJobType, object managedJobFunction0)
        {
            if (wrapperJobType == null) throw new ArgumentNullException("wrapperJobType");
            if (userJobType == null) throw new ArgumentNullException("userJobType");
            Delegate function = null;
            Invoker invoker = null;
            if (managedJobFunction0 != null)
            {
                if (managedJobFunction0 is not Delegate d)
                    throw new ArgumentException("managedJobFunction0 must be a delegate", nameof(managedJobFunction0));
                function = d;
                invoker = RuntimeFeature.IsDynamicCodeSupported ? InvokerFor(d.GetType()) : InvokerForNoDynamicCode(d);
            }
            return RegisterReflectionData(wrapperJobType, userJobType, UnsafeUtility.SizeOf(wrapperJobType), function, invoker);
        }

        /// <summary>Generic fast path for UnityEngine's built-in job producers: avoids reflection
        /// SizeOf(Type) and DynamicMethod codegen on both CoreCLR and NativeAOT.</summary>
        internal static IntPtr CreateReflectionData<T>(Type userJobType, Delegate managedJobFunction0, Invoker directInvoker) where T : struct
        {
            if (userJobType == null) throw new ArgumentNullException(nameof(userJobType));
            int size = UnsafeUtility.SizeOf<T>();
            UnsafeUtility.RegisterSize(typeof(T), size);
            return RegisterReflectionData(typeof(T), userJobType, size, managedJobFunction0, directInvoker);
        }

        static IntPtr RegisterReflectionData(Type wrapperJobType, Type userJobType, int size, Delegate execute, Invoker invoke)
        {
            var reflection = new JobReflection
            {
                Wrapper = wrapperJobType,
                User = userJobType,
                Name = JobName(userJobType),
                Size = size,
                Layout = JobLayout.For(wrapperJobType),
                Execute = execute,
                Invoke = invoke,
                DeferredListContainer = new JobLayout.Container
                {
                    Path = userJobType.Name + ".<deferred list>",
                    Access = ContainerAccess.Read,
                },
            };
            var handle = GCHandle.Alloc(reflection);
            lock (s_ReflectionLock) s_ReflectionHandles.Add(handle);
            return GCHandle.ToIntPtr(handle);
        }

        static readonly object s_ReflectionLock = new object();
        static readonly List<GCHandle> s_ReflectionHandles = new List<GCHandle>();

        internal static void ClearDomainState(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (oldContext == null) return;
            HashSet<IntPtr> freed = null;
            List<GCHandle> toFree = null;
            lock (s_ReflectionLock)
            {
                for (int i = s_ReflectionHandles.Count - 1; i >= 0; i--)
                {
                    var handle = s_ReflectionHandles[i];
                    if (!handle.IsAllocated) { s_ReflectionHandles.RemoveAt(i); continue; }
                    if (handle.Target is JobReflection r
                        && (GameDomain.BelongsTo(r.Wrapper, oldContext)
                            || GameDomain.BelongsTo(r.User, oldContext)
                            || GameDomain.BelongsTo(r.Execute, oldContext)))
                    {
                        (freed ??= new HashSet<IntPtr>()).Add(GCHandle.ToIntPtr(handle));
                        (toFree ??= new List<GCHandle>()).Add(handle);
                        s_ReflectionHandles.RemoveAt(i);
                    }
                }
            }
            if (freed != null)
                Unity.Burst.LowLevel.BurstCompilerService.ZeroSharedPointers(freed);
            if (toFree != null)
                for (int i = 0; i < toFree.Count; i++)
                    if (toFree[i].IsAllocated) toFree[i].Free();
            foreach (var key in s_Invokers.Keys)
                if (GameDomain.BelongsTo(key, oldContext))
                    s_Invokers.TryRemove(key, out _);
            JobLayout.ClearDomainState(oldContext);
        }

        static JobReflection Reflection(IntPtr reflectionData)
        {
            if (reflectionData == IntPtr.Zero) throw new InvalidOperationException("Reflection data was not set up by an Initialize() call.");
            return (JobReflection)GCHandle.FromIntPtr(reflectionData).Target;
        }

        /// <summary>Unity's name for a job type in messages: its declaring types and its name
        /// separated by ':', without namespace or generic arity.</summary>
        static string JobName(Type type)
        {
            var name = type.Name;
            int tick = name.IndexOf('`');
            if (tick >= 0) name = name.Substring(0, tick);
            for (var outer = type.DeclaringType; outer != null; outer = outer.DeclaringType)
            {
                var outerName = outer.Name;
                tick = outerName.IndexOf('`');
                if (tick >= 0) outerName = outerName.Substring(0, tick);
                name = outerName + ":" + name;
            }
            return name;
        }

        static readonly ConcurrentDictionary<Type, Invoker> s_Invokers = new ConcurrentDictionary<Type, Invoker>();

        static MethodInfo ValidateJobDelegateSignature(Type delegateType)
        {
            var invoke = delegateType.GetMethod("Invoke");
            var parameters = invoke?.GetParameters();
            if (invoke == null || invoke.ReturnType != typeof(void) || parameters == null || parameters.Length != 5 || !parameters[0].ParameterType.IsByRef ||
                parameters[1].ParameterType != typeof(IntPtr) || parameters[2].ParameterType != typeof(IntPtr) ||
                parameters[3].ParameterType != typeof(JobRanges).MakeByRefType() || parameters[4].ParameterType != typeof(int))
                throw new InvalidOperationException($"Unbound: the job function {delegateType} does not have the signature void (ref T, IntPtr, IntPtr, ref JobRanges, int) the job system calls");
            return invoke;
        }

        /// <summary>Calls a job function delegate <c>(ref T data, IntPtr, IntPtr, ref JobRanges, int)</c>
        /// with pointers, as the native side does.</summary>
        static Invoker InvokerFor(Type delegateType) => s_Invokers.GetOrAdd(delegateType, type =>
        {
            var invoke = ValidateJobDelegateSignature(type);
            var method = new DynamicMethod("InvokeJob", typeof(void),
                new[] { typeof(Delegate), typeof(IntPtr), typeof(IntPtr), typeof(IntPtr), typeof(IntPtr), typeof(int) }, typeof(JobSystem).Module, true);
            var il = method.GetILGenerator();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Castclass, type);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Ldarg_2);
            il.Emit(OpCodes.Ldarg_3);
            il.Emit(OpCodes.Ldarg_S, (byte)4);
            il.Emit(OpCodes.Ldarg_S, (byte)5);
            il.Emit(OpCodes.Callvirt, invoke);
            il.Emit(OpCodes.Ret);
            return (Invoker)method.CreateDelegate(typeof(Invoker));
        });

        /// <summary>NativeAOT-compatible job delegate invoker without DynamicMethod: invokes the static
        /// job function's managed entry point directly with byref arguments passed as pointers.</summary>
        internal static Invoker InvokerForNoDynamicCode(Delegate function)
        {
            if (function == null) throw new ArgumentNullException(nameof(function));
            ValidateJobDelegateSignature(function.GetType());
            if (function.Target != null || !function.Method.IsStatic || function.GetInvocationList().Length != 1)
                throw new NotSupportedException($"Unbound: job function {function.GetType()} must be a single static method under NativeAOT");
            IntPtr fnPtr = function.Method.MethodHandle.GetFunctionPointer();
            if (fnPtr == IntPtr.Zero || (fnPtr.ToInt64() & 0x3) != 0)
                throw new NotSupportedException($"Unbound: job function {function.GetType()} returned unsupported function pointer 0x{fnPtr.ToInt64():x} under NativeAOT");
            var rawPtr = (delegate*<IntPtr, IntPtr, IntPtr, IntPtr, int, void>)fnPtr;
            return (_, data, additional, patch, ranges, jobIndex) => rawPtr(data, additional, patch, ranges, jobIndex);
        }

        // ------------------------------------------------------------------ handles

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static JobRecord TryGetRecordLocked(ulong group)
        {
            uint low = (uint)group;
            if (low == 0) return null;
            uint slot = low - 1;
            var slots = s_Slots;
            if (slot >= (uint)slots.Length) return null;
            var record = slots[slot];
            return record != null && record.Id == group ? record : null;
        }

        static void SetRecordLocked(ulong id, JobRecord record)
        {
            uint low = (uint)id;
            if (low == 0) return;
            uint slot = low - 1;
            if (slot >= (uint)s_Slots.Length)
            {
                int newLen = Math.Max(s_Slots.Length * 2, (int)slot + 1);
                Array.Resize(ref s_Slots, newLen);
            }
            if (s_Slots[slot] == null) s_ActiveRecordCount++;
            s_Slots[slot] = record;
            if ((int)slot + 1 > s_MaxSlotUsed) s_MaxSlotUsed = (int)slot + 1;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static void RemoveRecordLocked(ulong id)
        {
            uint low = (uint)id;
            if (low == 0) return;
            uint slot = low - 1;
            var slots = s_Slots;
            if (slot < (uint)slots.Length)
            {
                var existing = slots[slot];
                if (existing != null && existing.Id == id)
                {
                    slots[slot] = null;
                    s_ActiveRecordCount--;
                }
            }
        }

        static JobRecord TryFindAndRetain(in JobHandle handle)
        {
            ulong group = handle.jobGroup;
            if (group == 0) return null;
            lock (s_RecordsLock)
            {
                var record = TryGetRecordLocked(group);
                if (record == null) return null;
                Interlocked.Increment(ref record.RefCount);
                return record;
            }
        }

        /// <summary>The unsynced job of a handle, or null. Only for engine internals that own
        /// the newly-scheduled handle before returning it.</summary>
        internal static JobRecord RecordOf(JobHandle handle)
        {
            ulong group = handle.jobGroup;
            if (group == 0) return null;
            lock (s_RecordsLock)
                return TryGetRecordLocked(group);
        }

        internal static bool IsSynced(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return true;
            try { return record.Synced; }
            finally { ReleaseRecordRef(record); }
        }

        /// <summary>A caller's job is synced once completed; a combination of its jobs once the
        /// jobs it combines are (a caller need not complete the combined handle itself).</summary>
        internal static bool IsSyncedOrCombineOfSynced(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return true;
            try { return IsSyncedOrCombineOfSynced(record); }
            finally { ReleaseRecordRef(record); }
        }

        static bool IsSyncedOrCombineOfSynced(JobRecord record)
        {
            if (record == null || record.Synced) return true;
            if (record.Reflection != null || !record.Done) return false;
            var deps = record.Dependencies;
            for (int i = 0; i < deps.Count; i++)
                if (!IsSyncedOrCombineOfSynced(deps[i])) return false;
            return true;
        }

        /// <summary>Whether <paramref name="dependency"/> is <paramref name="of"/>'s job or one of
        /// its (transitive) dependencies, or <paramref name="dependency"/> is already synced.</summary>
        internal static bool IsDependencyOrSynced(JobHandle of, JobHandle dependency)
        {
            if (dependency.jobGroup == 0 || dependency.jobGroup == of.jobGroup) return true;
            var depRecord = TryFindAndRetain(dependency);
            if (depRecord == null) return true;
            try
            {
                if (depRecord.Synced) return true;
                var ofRecord = TryFindAndRetain(of);
                if (ofRecord == null) return false;
                try { return IsDependency(ofRecord, depRecord); }
                finally { ReleaseRecordRef(ofRecord); }
            }
            finally { ReleaseRecordRef(depRecord); }
        }

        [ThreadStatic] static HashSet<JobRecord> t_DepVisited;

        internal static bool IsDependency(JobRecord of, JobRecord job)
        {
            if (of == null) return false;
            if (of == job) return true;
            if (of.ChainId != 0 && of.ChainId == job.ChainId)
                return job.ChainDepth <= of.ChainDepth;
            var deps = of.Dependencies;
            if (deps.Count == 0) return false;
            if (deps.Count == 1 && deps[0].Dependencies.Count == 0) return deps[0] == job;
            var visited = t_DepVisited ??= new HashSet<JobRecord>(ReferenceEqualityComparer.Instance);
            visited.Clear();
            try
            {
                return IsDependencyVisited(of, job, visited);
            }
            finally
            {
                visited.Clear();
            }
        }

        static bool IsDependencyVisited(JobRecord of, JobRecord job, HashSet<JobRecord> visited)
        {
            if (of == null) return false;
            if (of == job) return true;
            if (!visited.Add(of)) return false;
            var deps = of.Dependencies;
            for (int i = 0; i < deps.Count; i++)
                if (IsDependencyVisited(deps[i], job, visited)) return true;
            return false;
        }

        /// <summary>O(V + E) visited-stamped dependency walk invoked while holding <see cref="Safety"/>'s
        /// lock: avoids exponential traversal on diamond <c>CombineDependencies</c> graphs with zero allocations.</summary>
        internal static bool IsDependencyStamped(JobRecord of, JobRecord job, long stamp)
        {
            if (of == null || of.Synced) return false;
            if (of == job) return true;
            if (of.DepVisitStamp == stamp) return false;
            of.DepVisitStamp = stamp;
            var deps = of.Dependencies;
            for (int i = 0; i < deps.Count; i++)
                if (IsDependencyStamped(deps[i], job, stamp)) return true;
            return false;
        }

        [ThreadStatic] static Stack<JobRecord> t_MarkStack;

        /// <summary>Stamps <paramref name="root"/> and all its unsynced transitive dependencies with
        /// <paramref name="stamp"/> iteratively (zero allocations, stack-safe on deep chains). Called
        /// while holding <see cref="Safety"/>'s lock.</summary>
        internal static void MarkAncestors(JobRecord root, long stamp)
        {
            if (root == null || root.Synced || root.DepVisitStamp == stamp) return;
            var stack = t_MarkStack ??= new Stack<JobRecord>(32);
            stack.Clear();
            root.DepVisitStamp = stamp;
            stack.Push(root);
            while (stack.Count > 0)
            {
                var cur = stack.Pop();
                var deps = cur.Dependencies;
                for (int i = 0; i < deps.Count; i++)
                {
                    var d = deps[i];
                    if (d != null && !d.Synced && d.DepVisitStamp != stamp)
                    {
                        d.DepVisitStamp = stamp;
                        stack.Push(d);
                    }
                }
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static uint NextCombineStampLocked()
        {
            uint stamp = unchecked(++s_CombineVisitStamp);
            if (stamp == 0)
            {
                var slots = s_Slots;
                int limit = Math.Min(s_MaxSlotUsed, slots.Length);
                for (int i = 0; i < limit; i++)
                {
                    var rec = slots[i];
                    if (rec != null) rec.CombineVisitStamp = 0;
                }
                stamp = ++s_CombineVisitStamp;
            }
            return stamp;
        }

        internal static void SetCombineVisitStampForTests(uint stamp)
        {
            lock (s_RecordsLock) s_CombineVisitStamp = stamp;
        }

        internal static JobHandle Combine(JobHandle* handles, int count)
        {
            if (handles == null || count <= 0) return default;
            var dependencies = t_CombineScratch ??= new List<JobRecord>(CombineSmallThreshold);
            dependencies.Clear();
            try
            {
                lock (s_RecordsLock)
                {
                    uint stamp = NextCombineStampLocked();
                    for (int i = 0; i < count; i++)
                    {
                        ulong group = handles[i].jobGroup;
                        if (group == 0) continue;
                        var record = TryGetRecordLocked(group);
                        if (record == null || record.Synced || record.CombineVisitStamp == stamp) continue;
                        record.CombineVisitStamp = stamp;
                        Interlocked.Increment(ref record.RefCount);
                        dependencies.Add(record);
                    }
                }
                int depCount = dependencies.Count;
                if (depCount == 0) return default;
                if (depCount == 1) return dependencies[0].Handle;
                var combined = RentCombineRecord(depCount);
                try
                {
                    combined.ChainDepth = 0;
                    combined.ChainId = Interlocked.Increment(ref s_NextChainId);
                    var combinedDeps = combined.Dependencies;
                    if (combinedDeps.Capacity < depCount)
                        combinedDeps.Capacity = depCount;
                    for (int i = 0; i < depCount; i++) combinedDeps.Add(dependencies[i]);
                    dependencies.Clear();
                    if (depCount <= CombineSmallThreshold)
                    {
                        ulong* ids = stackalloc ulong[depCount];
                        for (int i = 0; i < depCount; i++) ids[i] = combinedDeps[i].Id;
                        combined.Id = Api->Combine(GCHandle.ToIntPtr(combined.Self), ids, depCount);
                    }
                    else
                    {
                        var ids = t_CombineIdScratch;
                        if (ids == null || ids.Length < depCount)
                        {
                            int newSize = ids == null ? 256 : ids.Length;
                            while (newSize < depCount)
                                newSize = newSize <= (int.MaxValue / 2) ? newSize * 2 : depCount;
                            ids = new ulong[newSize];
                            t_CombineIdScratch = ids;
                        }
                        for (int i = 0; i < depCount; i++) ids[i] = combinedDeps[i].Id;
                        fixed (ulong* p = ids) combined.Id = Api->Combine(GCHandle.ToIntPtr(combined.Self), p, depCount);
                    }
                    var handle = combined.Handle;
                    lock (s_RecordsLock) SetRecordLocked(combined.Id, combined);
                    return handle;
                }
                catch
                {
                    CleanupUnregisteredRecord(combined);
                    throw;
                }
            }
            finally
            {
                for (int i = 0; i < dependencies.Count; i++) ReleaseRecordRef(dependencies[i]);
                dependencies.Clear();
            }
        }

        static JobRecord RentCombineRecord(int depCount)
        {
            JobRecord record = null;
            if (depCount > CombineSmallThreshold)
            {
                if (PlayerLoopDriver.IsMainThread)
                {
                    var local = t_MainCombineRecordPool;
                    if (local != null && local.Count > 0) record = local.Pop();
                }
                if (record == null)
                {
                    lock (s_CombineRecordPoolLock)
                        record = s_CombineRecordPool.Count > 0 ? s_CombineRecordPool.Pop() : null;
                }
            }
            return record != null ? InitRentedRecord(record, "CombineDependencies", null) : RentRecord("CombineDependencies", null);
        }

        static JobRecord RentRecord(string name, JobReflection reflection)
        {
            JobRecord record = null;
            if (PlayerLoopDriver.IsMainThread)
            {
                var local = t_MainRecordPool;
                if (local != null && local.Count > 0) record = local.Pop();
            }
            if (record == null)
            {
                lock (s_RecordPoolLock)
                    record = s_RecordPool.Count > 0 ? s_RecordPool.Pop() : null;
            }
            if (record == null)
            {
                record = new JobRecord();
                record.Self = GCHandle.Alloc(record);
            }
            return InitRentedRecord(record, name, reflection);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static JobRecord InitRentedRecord(JobRecord record, string name, JobReflection reflection)
        {
            record.Id = 0;
            record.Name = name;
            record.Reflection = reflection;
            record.AdditionalData = IntPtr.Zero;
            record.BufferRangePatchData = IntPtr.Zero;
            record.Ranges = null;
            record.Participants = 1;
            record.Parallel = false;
            record.Transform = false;
            record.TransformReadOnly = false;
            record.NeedsPrepare = false;
            record.m_SyncState = 0;
            record.InBeforeStart = false;
            record.PrepareFailed = false;
            record.OnFinished = null;
            record.BeforeStart = null;
            record.Prepared = 0;
            record.DeferredList = null;
            record.DeferredBatchSize = 0;
            record.Dependencies.Clear();
            record.Nodes.Clear();
            record.Shadows.Clear();
            record.Deallocations.Clear();
            record.CombineVisitStamp = 0;
            record.ChainId = 0;
            record.ChainDepth = 0;
            record.ChainContinued = 0;
            record.RefCount = 1;
            return record;
        }

        static void AddDependency(JobRecord parent, JobRecord dependency)
        {
            Interlocked.Increment(ref dependency.RefCount);
            parent.Dependencies.Add(dependency);
            if (dependency.ChainId != 0 && Interlocked.Exchange(ref dependency.ChainContinued, 1) == 0)
            {
                parent.ChainDepth = dependency.ChainDepth + 1;
                parent.ChainId = dependency.ChainId;
            }
            else
            {
                parent.ChainDepth = 0;
                parent.ChainId = Interlocked.Increment(ref s_NextChainId);
            }
        }

        const int PooledRangesMaxJobs = 32;
        const int PooledRangesMaxCount = 4096;
        static readonly object s_RangesPoolLock = new object();
        static readonly IntPtr[] s_RangesPool = new IntPtr[PooledRangesMaxCount];
        static int s_RangesPoolCount;
        [ThreadStatic] static IntPtr[] t_MainRangesPool;
        [ThreadStatic] static int t_MainRangesPoolCount;

        static bool UseMainThreadRangesPool => PlayerLoopDriver.MainThreadId >= 0 && PlayerLoopDriver.IsMainThread;

        static JobRanges* RentRanges(int n)
        {
            if (n <= PooledRangesMaxJobs)
            {
                IntPtr ptr = IntPtr.Zero;
                if (UseMainThreadRangesPool && t_MainRangesPoolCount > 0)
                {
                    ptr = t_MainRangesPool[--t_MainRangesPoolCount];
                }
                else
                {
                    lock (s_RangesPoolLock)
                    {
                        if (s_RangesPoolCount > 0)
                            ptr = s_RangesPool[--s_RangesPoolCount];
                    }
                }
                if (ptr != IntPtr.Zero)
                {
                    var ranges = (JobRanges*)ptr;
                    *ranges = default;
                    return ranges;
                }
            }
            int allocJobs = n <= PooledRangesMaxJobs ? PooledRangesMaxJobs : n;
            return (JobRanges*)NativeMemory.AllocZeroed((nuint)(sizeof(JobRanges) + 4 * 3 * allocJobs));
        }

        static void ReturnRanges(JobRanges* ranges)
        {
            if (ranges == null) return;
            if (ranges->NumJobs <= PooledRangesMaxJobs)
            {
                if (UseMainThreadRangesPool)
                {
                    var local = t_MainRangesPool ??= new IntPtr[PooledRangesMaxCount];
                    if (t_MainRangesPoolCount < PooledRangesMaxCount)
                    {
                        local[t_MainRangesPoolCount++] = (IntPtr)ranges;
                        return;
                    }
                }
                lock (s_RangesPoolLock)
                {
                    if (s_RangesPoolCount < PooledRangesMaxCount)
                    {
                        s_RangesPool[s_RangesPoolCount++] = (IntPtr)ranges;
                        return;
                    }
                }
            }
            NativeMemory.Free(ranges);
        }

        static void CleanupUnregisteredRecord(JobRecord record)
        {
            Safety.JobSynced(record);
            ReturnRanges(record.Ranges);
            record.Ranges = null;
            record.BufferRangePatchData = IntPtr.Zero;
            if (record.AdditionalData != IntPtr.Zero && record.Transform)
                TransformAccessArrayData.ReleaseJobData(record.AdditionalData);
            record.AdditionalData = IntPtr.Zero;
            ReleaseRecordRef(record);
        }

        [ThreadStatic] static Stack<JobRecord> t_ReleaseStack;
        [ThreadStatic] static bool t_ReleasingRefs;

        static void ReleaseRecordRef(JobRecord record)
        {
            if (Interlocked.Decrement(ref record.RefCount) != 0) return;
            bool useScratch = !t_ReleasingRefs;
            var stack = useScratch ? (t_ReleaseStack ??= new Stack<JobRecord>(16)) : new Stack<JobRecord>(8);
            if (useScratch) t_ReleasingRefs = true;
            try
            {
                stack.Push(record);
                while (stack.Count > 0)
                {
                    var cur = stack.Pop();
                    ulong id = cur.Id;
                    cur.Id = 0;
                    if (id != 0) Api->Release(id);
                    var deps = cur.Dependencies;
                    for (int i = 0; i < deps.Count; i++)
                    {
                        var dep = deps[i];
                        if (Interlocked.Decrement(ref dep.RefCount) == 0)
                            stack.Push(dep);
                    }
                    deps.Clear();
                    cur.Name = null;
                    cur.Reflection = null;
                    cur.OnFinished = null;
                    cur.BeforeStart = null;
                    cur.Nodes.Clear();
                    cur.Shadows.Clear();
                    cur.Deallocations.Clear();
                    bool pooled = false;
                    if (deps.Capacity > CombineSmallThreshold)
                    {
                        if (PlayerLoopDriver.IsMainThread)
                        {
                            var localCombine = t_MainCombineRecordPool ??= new Stack<JobRecord>(16);
                            if (localCombine.Count < MaxPooledCombineRecords)
                            {
                                localCombine.Push(cur);
                                pooled = true;
                            }
                        }
                        if (!pooled)
                        {
                            lock (s_CombineRecordPoolLock)
                            {
                                if (s_CombineRecordPool.Count < MaxPooledCombineRecords)
                                {
                                    s_CombineRecordPool.Push(cur);
                                    pooled = true;
                                }
                            }
                        }
                    }
                    else
                    {
                        if (PlayerLoopDriver.IsMainThread)
                        {
                            var local = t_MainRecordPool ??= new Stack<JobRecord>(128);
                            if (local.Count < MaxPooledRecords)
                            {
                                local.Push(cur);
                                pooled = true;
                            }
                        }
                        if (!pooled)
                        {
                            lock (s_RecordPoolLock)
                            {
                                if (s_RecordPool.Count < MaxPooledRecords)
                                {
                                    s_RecordPool.Push(cur);
                                    pooled = true;
                                }
                            }
                        }
                    }
                    if (!pooled)
                    {
                        if (cur.Data != null)
                        {
                            NativeMemory.AlignedFree(cur.Data);
                            cur.Data = null;
                            cur.DataCapacity = 0;
                        }
                        if (cur.Self.IsAllocated) cur.Self.Free();
                    }
                }
            }
            finally
            {
                stack.Clear();
                if (useScratch) t_ReleasingRefs = false;
            }
        }

        /// <summary>Jobs needing caller-side setup enter the graph with cleanup installed, but
        /// cannot run until Publish, including when another thread flushes or waits.</summary>
        static JobHandle Register(JobRecord record, Action reservationCleanup)
        {
            ulong dependency = record.Dependencies.Count != 0 ? record.Dependencies[0].Id : 0;
            var user = GCHandle.ToIntPtr(record.Self);
            record.OnFinished = reservationCleanup;
            record.Id = reservationCleanup == null ? Api->Schedule(user, dependency) : Api->Reserve(user, dependency);
            var handle = record.Handle;
            if (record.Transform) Interlocked.Increment(ref s_PendingTransformJobs);
            lock (s_RecordsLock) SetRecordLocked(record.Id, record);
            return handle;
        }

        internal static void Publish(JobHandle handle)
        {
            if (Api->Publish(handle.jobGroup) == 0)
                throw new InvalidOperationException("Unbound: cannot publish a job without an active reservation");
        }

        // ------------------------------------------------------------------ scheduling

        internal enum Kind
        {
            Single,
            ParallelFor,
            Transform,
            TransformReadOnly,
        }

        /// <summary>A parallel-for over the length a list has when the job starts.</summary>
        internal static JobHandle ScheduleDeferred(ref JobsUtility.JobScheduleParameters parameters, int innerloopBatchCount, void* listData, void* listSafety)
        {
            // The job reads the list's length when it starts: it is one of the list's readers.
            var safety = listSafety != null ? *(AtomicSafetyHandle*)listSafety : default;
            return Schedule(ref parameters, Kind.ParallelFor, 0, innerloopBatchCount, default, listData, safety);
        }

        /// <summary>Schedules a job. Its Execute gets as additional data the transforms' job data
        /// (transform jobs), the deferred list (deferred parallel-for jobs, as Unity passes it) or
        /// <paramref name="additionalData"/>, which the caller owns.</summary>
        /// <summary>The containers a Schedule checks, reused by the thread's next Schedule.</summary>
        [ThreadStatic] static List<(JobLayout.Container Container, int Offset, AtomicSafetyHandle Handle, Safety.Node Node)> t_ScheduleHandles;

        internal static JobHandle Schedule(ref JobsUtility.JobScheduleParameters parameters, Kind kind, int arrayLength, int innerloopBatchCount, IntPtr transforms = default, void* deferredList = null, AtomicSafetyHandle deferredListSafety = default, void* additionalData = null, Action reservationCleanup = null)
        {
            var reflection = Reflection(parameters.ReflectionData);
            if (reflection.Invoke == null)
                throw new InvalidOperationException($"Unbound: {reflection.Name} is a job Unity runs in native engine code, which Unbound does not implement");
            var mode = (ScheduleMode)parameters.ScheduleMode;
            var layout = reflection.Layout;
            // Zero-length parallel-for and transform jobs without [DeallocateOnJobCompletion]
            // return their dependency immediately without validating containers or scheduling
            // work (matches the Unity 6000.0.71f1 Editor).
            if (!layout.HasDeallocateOnCompletion)
            {
                bool zeroLength = (kind == Kind.ParallelFor && deferredList == null && arrayLength == 0) ||
                    ((kind == Kind.Transform || kind == Kind.TransformReadOnly) && TransformAccessArrayData.From(transforms).Count == 0);
                if (zeroLength)
                {
                    if (mode == ScheduleMode.Run)
                    {
                        if (parameters.Dependency.jobGroup != 0) Complete(parameters.Dependency);
                        return default;
                    }
                    return parameters.Dependency;
                }
            }
            if (layout.Error != null) throw new InvalidOperationException(layout.Error);
            var dependency = TryFindAndRetain(parameters.Dependency);
            try
            {
                var activeDependency = dependency != null && !dependency.Synced ? dependency : null;
                bool parallel = mode != ScheduleMode.Single && kind != Kind.Single && mode != ScheduleMode.Run;
                var source = (byte*)parameters.JobDataPtr;

                // The containers: valid, not temp memory, not aliased, not used by a job this one does not depend on.
                // Schedule runs no user code: the thread's list is free.
                var handles = t_ScheduleHandles ??= new List<(JobLayout.Container Container, int Offset, AtomicSafetyHandle Handle, Safety.Node Node)>();
                handles.Clear();
                var layoutContainers = layout.Containers;
                bool anyWriteSeen = false;
                for (int ci = 0; ci < layoutContainers.Count; ci++)
                {
                    var container = layoutContainers[ci];
                    bool isWrite = (container.Access & ContainerAccess.Write) != 0;
                    var cHandles = container.Handles;
                    for (int hi = 0; hi < cHandles.Count; hi++)
                    {
                        int offset = cHandles[hi];
                        var handle = *(AtomicSafetyHandle*)(source + offset);
                        if (handle.versionNode == IntPtr.Zero)
                            throw new InvalidOperationException($"The {Safety.TypeName(handle.staticSafetyId)} {container.Path} has not been assigned or constructed. All containers must be valid when scheduling a job.");
                        var node = Safety.ResolveAliveNode(handle);
                        if (node == null)
                            throw new InvalidOperationException($"The {Safety.TypeName(handle.staticSafetyId)} {container.Path} has been deallocated. All containers must be valid when scheduling a job.");
                        if (node.Temp)
                            throw new InvalidOperationException($"The {Safety.TypeName(handle.staticSafetyId)} {container.Path} is allocated with Temp memory. Temp memory containers cannot be used when scheduling a job, use TempJob instead.");
                        if (node.Nested)
                            throw new InvalidOperationException($"The {Safety.TypeName(handle.staticSafetyId)} {container.Path} contains nested native containers. Nested native containers are illegal in jobs.");
                        // Matches the Unity 6000.0.71f1 Editor (tests/projects/meshdatajobs acquired.job).
                        if (isWrite && Safety.IsReadOnlyView(handle, node))
                            throw new InvalidOperationException($"The {Safety.TypeName(handle.staticSafetyId)} {container.Path} must be marked [ReadOnly] in the job {reflection.Name}, because the container itself is marked read only.");
                        if (parallel && isWrite && !container.DisableParallelForRestriction &&
                            !container.AtomicWriteOnly && (!container.SupportsMinMax || container.MinOffset < 0))
                            throw new InvalidOperationException($"{container.Path} is not declared [ReadOnly] in a IJobParallelFor job. The container does not support parallel writing. Please use a more suitable container type.");
                        if (isWrite || anyWriteSeen)
                        {
                            var span = CollectionsMarshal.AsSpan(handles);
                            for (int oi = 0; oi < span.Length; oi++)
                            {
                                ref readonly var other = ref span[oi];
                                if (other.Handle.versionNode != handle.versionNode) continue;
                                if (!isWrite && (other.Container.Access & ContainerAccess.Write) == 0) continue;
                                var type = Safety.TypeName(handle.staticSafetyId);
                                var (writer, second) = (other.Container.Access & ContainerAccess.Write) != 0 ? (other.Container, container) : (container, other.Container);
                                throw new InvalidOperationException($"The writeable {type} {writer.Path} is the same {type} as {second.Path}, two containers may not be the same (aliasing).");
                            }
                        }
                        if (isWrite) anyWriteSeen = true;
                        handles.Add((container, offset, handle, node));
                    }
                }
                if (deferredListSafety.versionNode != IntPtr.Zero)
                {
                    var defNode = Safety.ResolveAliveNode(deferredListSafety);
                    if (defNode == null)
                        throw new InvalidOperationException($"The {Safety.TypeName(deferredListSafety.staticSafetyId)} the job's length is deferred to has been deallocated. All containers must be valid when scheduling a job.");
                    handles.Add((reflection.DeferredListContainer, -1, deferredListSafety, defNode));
                }
                var record = RentRecord(reflection.Name, reflection);
                JobHandle jobHandle;
                int participants;
                bool registered = false;
                try
                {
                    // Reuse pooled job data buffer when large enough to avoid per-schedule AlignedAlloc/Free.
                    int size = Math.Max(reflection.Size, 1);
                    if (record.Data == null || record.DataCapacity < size)
                    {
                        if (record.Data != null) NativeMemory.AlignedFree(record.Data);
                        int allocSize = Math.Max(size, 64);
                        record.Data = (byte*)NativeMemory.AlignedAlloc((nuint)allocSize, 16);
                        record.DataCapacity = allocSize;
                    }
                    Buffer.MemoryCopy(source, record.Data, record.DataCapacity, reflection.Size);
                    for (int ni = 0; ni < layout.NullOnSchedule.Count; ni++)
                        *(IntPtr*)(record.Data + layout.NullOnSchedule[ni]) = IntPtr.Zero;

                    // Assign dependency edges and chain identity BEFORE Safety.CheckAndRegisterJob
                    // publishes `record` under Safety.s_Lock so concurrent readers always observe
                    // finalized ChainDepth/ChainId values.
                    if (activeDependency != null) AddDependency(record, activeDependency);
                    else
                    {
                        record.ChainDepth = 0;
                        record.ChainId = Interlocked.Increment(ref s_NextChainId);
                    }

                    // Validate container conflicts, patch job copies, and register uses in one lock acquisition.
                    if (handles.Count > 0 || layout.Unchecked.Count > 0)
                    {
                        var error = Safety.CheckAndRegisterJob(record, record.Data, handles, layout.Unchecked, reflection.Name, activeDependency);
                        if (error != null)
                            throw new InvalidOperationException(error);
                    }

                    // Register [DeallocateOnJobCompletion] once per container (checked or unchecked).
                    if (layout.HasDeallocateOnCompletion)
                    {
                        for (int ui = 0; ui < layout.Unchecked.Count; ui++)
                        {
                            var container = layout.Unchecked[ui];
                            if (container.DeallocateOnCompletion && container.BufferOffset >= 0 && container.AllocatorOffset >= 0)
                            {
                                AtomicSafetyHandle firstHandle = container.Handles.Count > 0
                                    ? *(AtomicSafetyHandle*)(source + container.Handles[0])
                                    : default;
                                var buffer = *(IntPtr*)(source + container.BufferOffset);
                                var allocator = *(Allocator*)(source + container.AllocatorOffset);
                                if (buffer != IntPtr.Zero && allocator > Allocator.None)
                                    record.Deallocations.Add((buffer, allocator, firstHandle));
                            }
                        }
                        for (int ci = 0; ci < layoutContainers.Count; ci++)
                        {
                            var container = layoutContainers[ci];
                            if (container.DeallocateOnCompletion && container.BufferOffset >= 0 && container.AllocatorOffset >= 0)
                            {
                                AtomicSafetyHandle firstHandle = container.Handles.Count > 0
                                    ? *(AtomicSafetyHandle*)(source + container.Handles[0])
                                    : default;
                                var buffer = *(IntPtr*)(source + container.BufferOffset);
                                var allocator = *(Allocator*)(source + container.AllocatorOffset);
                                if (buffer != IntPtr.Zero && allocator > Allocator.None)
                                    record.Deallocations.Add((buffer, allocator, firstHandle));
                            }
                        }
                    }
                    record.BufferRangePatchData = (parallel || kind == Kind.Transform || kind == Kind.TransformReadOnly)
                        ? layout.ParallelRangePatchData
                        : IntPtr.Zero;
                    record.NeedsPrepare = layout.HasDeferredConvert || kind == Kind.TransformReadOnly || deferredList != null;
                    if (deferredList != null)
                    {
                        // The length is the list's when the job starts (PrepareToRun).
                        record.DeferredList = deferredList;
                        record.DeferredBatchSize = innerloopBatchCount;
                        record.Parallel = true;
                        record.AdditionalData = (IntPtr)deferredList;
                    }
                    else
                    {
                        PrepareRanges(record, kind, mode, arrayLength, innerloopBatchCount, transforms);
                    }
                    if (additionalData != null) record.AdditionalData = (IntPtr)additionalData;

                    participants = record.Participants;
                    jobHandle = Register(record, reservationCleanup);
                    registered = true;
                }
                catch
                {
                    if (!registered) CleanupUnregisteredRecord(record);
                    throw;
                }
                if (mode == ScheduleMode.Run)
                {
                    // Run executes now on this thread (after its dependencies) and is synced at once.
                    Complete(jobHandle);
                    return default;
                }
                if (Trace.JobsOn) Trace.Jobs($"scheduled {reflection.Name} #{jobHandle.jobGroup:x} ({participants} participants)");
                return jobHandle;
            }
            finally
            {
                if (dependency != null) ReleaseRecordRef(dependency);
            }
        }

        internal static void PatchBufferMinMaxRanges(IntPtr bufferRangePatchData, void* jobdata, int startIndex, int rangeSize)
        {
            if (bufferRangePatchData == IntPtr.Zero) return;
            var data = (int*)bufferRangePatchData;
            for (int i = 0; i < data[0]; i++)
            {
                *(int*)((byte*)jobdata + data[1 + 2 * i]) = startIndex;
                *(int*)((byte*)jobdata + data[2 + 2 * i]) = startIndex + rangeSize - 1;
            }
        }

        static void PrepareRanges(JobRecord record, Kind kind, ScheduleMode mode, int arrayLength, int batchSize, IntPtr transforms)
        {
            record.Transform = kind == Kind.Transform || kind == Kind.TransformReadOnly;
            record.TransformReadOnly = kind == Kind.TransformReadOnly;
            record.Parallel = kind != Kind.Single;
            int total;
            int n;
            JobRanges* ranges;
            int* startEnd;
            int* cursors;
            if (kind == Kind.Single)
            {
                total = 1;
                batchSize = 1;
                n = 1;
                record.Participants = 1;
                ranges = RentRanges(1);
                startEnd = (int*)(ranges + 1);
                cursors = startEnd + 2;
                startEnd[0] = 0;
                startEnd[1] = 1;
                cursors[0] = 0;
            }
            else if (kind == Kind.Transform)
            {
                // Transforms of one hierarchy run on one thread: a range per root.
                var array = TransformAccessArrayData.From(transforms);
                record.AdditionalData = array.PrepareForJob(readOnly: false);
                total = array.Count;
                var chunks = array.HierarchyRanges(mode == ScheduleMode.Run ? 1 : MaximumWorkers + 1);
                batchSize = Math.Max(1, total);
                n = chunks.Count;
                record.Participants = n;
                ranges = RentRanges(n);
                startEnd = (int*)(ranges + 1);
                cursors = startEnd + 2 * n;
                for (int j = 0; j < n; j++)
                {
                    startEnd[2 * j] = chunks[j].Begin;
                    startEnd[2 * j + 1] = chunks[j].End;
                    cursors[j] = chunks[j].Begin;
                }
            }
            else
            {
                if (kind == Kind.TransformReadOnly)
                {
                    var array = TransformAccessArrayData.From(transforms);
                    record.AdditionalData = array.PrepareForJob(readOnly: true);
                    arrayLength = array.Count;
                }
                total = Math.Max(0, arrayLength);
                batchSize = Math.Clamp(batchSize, 1, Math.Max(1, total));
                int batches = (int)(((long)total + batchSize - 1) / batchSize);
                n = mode == ScheduleMode.Parallel ? Math.Max(1, Math.Min(batches, MaximumWorkers + 1)) : 1;
                record.Participants = n;
                ranges = RentRanges(n);
                startEnd = (int*)(ranges + 1);
                cursors = startEnd + 2 * n;
                // Contiguous batches per participant; a finished participant steals from the others.
                for (int j = 0; j < n; j++)
                {
                    long firstBatch = (long)batches * j / n;
                    long endBatch = (long)batches * (j + 1) / n;
                    int begin = (int)Math.Min(total, firstBatch * batchSize);
                    int end = (int)Math.Min(total, endBatch * batchSize);
                    startEnd[2 * j] = begin;
                    startEnd[2 * j + 1] = end;
                    cursors[j] = begin;
                }
            }
            ranges->BatchSize = batchSize;
            ranges->NumJobs = n;
            ranges->TotalIterationCount = total;
            ranges->StartEndIndex = (IntPtr)startEnd;
            record.Ranges = ranges;
        }

        /// <summary>The next batch for <paramref name="jobIndex"/>: from its own range, else stolen from
        /// another participant's.</summary>
        internal static bool GetWorkStealingRange(ref JobRanges ranges, int jobIndex, out int beginIndex, out int endIndex)
        {
            int n = ranges.NumJobs;
            int* startEnd = (int*)ranges.StartEndIndex;
            int* cursors = startEnd + 2 * n;
            int batch = Math.Max(1, ranges.BatchSize);
            for (int k = 0; k < n; k++)
            {
                int j = (jobIndex + k) % n;
                int end = startEnd[2 * j + 1];
                // Advance only to the end, even when several participants race for the last batch.
                int begin = Volatile.Read(ref cursors[j]);
                while (begin < end)
                {
                    int next = (int)Math.Min((long)begin + batch, end);
                    int observed = Interlocked.CompareExchange(ref cursors[j], next, begin);
                    if (observed == begin)
                    {
                        beginIndex = begin;
                        endIndex = next;
                        return true;
                    }
                    begin = observed;
                }
            }
            beginIndex = endIndex = 0;
            return false;
        }

        // ------------------------------------------------------------------ execution

        static readonly object s_BeforeStartLock = new object();
        /// <summary>Batched jobs with <see cref="JobRecord.BeforeStart"/> work due (held natively until it ran).</summary>
        static readonly List<JobRecord> s_BeforeStart = new List<JobRecord>();

        /// <summary>Makes the batched jobs available to the workers.</summary>
        internal static void Flush()
        {
            if (s_Api == null) return;
            RunBatchBeforeStart();
            Api->Flush();
        }

        [ThreadStatic] static List<JobRecord> t_BeforeStart;

        /// <summary>The batched jobs' <see cref="JobRecord.BeforeStart"/> work. It is main-thread
        /// work: a flush from another thread leaves such jobs batched (they are held). A Complete
        /// runs it on the completing thread (OnPrepare); particle jobs, the only users, are
        /// completed by the main thread.</summary>
        static void RunBatchBeforeStart()
        {
            if (!PlayerLoopDriver.IsMainThread) return;
            bool useScratch = !t_RunningBeforeStart;
            var due = useScratch ? (t_BeforeStart ??= new List<JobRecord>()) : new List<JobRecord>();
            List<JobRecord> stale = null;
            if (useScratch) t_RunningBeforeStart = true;
            try
            {
                due.Clear();
                lock (s_BeforeStartLock)
                {
                    if (s_BeforeStart.Count == 0) return;
                    for (int i = s_BeforeStart.Count - 1; i >= 0; i--)
                    {
                        var record = s_BeforeStart[i];
                        if (Volatile.Read(ref record.BeforeStart) == null)
                        {
                            s_BeforeStart.RemoveAt(i);
                            record.InBeforeStart = false;
                            (stale ??= new List<JobRecord>()).Add(record);
                        }
                        else
                        {
                            s_BeforeStart.RemoveAt(i);
                            record.InBeforeStart = false;
                            due.Add(record);
                        }
                    }
                }
                if (stale != null)
                    for (int i = 0; i < stale.Count; i++) ReleaseRecordRef(stale[i]);
                for (int i = due.Count - 1; i >= 0; i--)
                {
                    var record = due[i];
                    due[i] = null;
                    try { RunBeforeStart(record); }
                    finally { ReleaseRecordRef(record); }
                }
            }
            finally
            {
                for (int i = 0; i < due.Count; i++)
                    if (due[i] != null) ReleaseRecordRef(due[i]);
                due.Clear();
                if (useScratch) t_RunningBeforeStart = false;
            }
        }

        static void RunBeforeStart(JobRecord record)
        {
            var action = Interlocked.Exchange(ref record.BeforeStart, null);
            if (action == null) return;
            try { action(); }
            finally { UpdateHold(record); }
        }

        /// <summary>Holds the native job in the batch while its BeforeStart work is due.</summary>
        static void UpdateHold(JobRecord record)
        {
            if (record.Id != 0) Api->SetHeld(record.Id, Volatile.Read(ref record.BeforeStart) != null ? 1 : 0);
        }

        /// <summary>Work the main thread does right before the scheduled job starts: when it is flushed
        /// to the workers or run by a Complete. Set on the main thread right after Schedule, before
        /// anything can flush it; a job already handed out runs the work at once.</summary>
        internal static void SetBeforeStart(JobHandle handle, Action action)
        {
            var record = TryFindAndRetain(handle);
            if (record != null)
            {
                try
                {
                    lock (s_BeforeStartLock)
                    {
                        if (!record.Synced)
                        {
                            record.BeforeStart = action;
                            if (Api->SetHeld(record.Id, 1) != 0)
                            {
                                if (!record.InBeforeStart)
                                {
                                    record.InBeforeStart = true;
                                    s_BeforeStart.Add(record);
                                    record = null; // transfer retained ref to s_BeforeStart
                                }
                                return;
                            }
                            record.BeforeStart = null;
                        }
                    }
                    UpdateHold(record);
                }
                finally
                {
                    if (record != null) ReleaseRecordRef(record);
                }
            }
            action();
        }

        /// <summary>Hands one engine job to the workers now, leaving the caller's batched jobs
        /// batched: engine work such as an asynchronous file read starts when it is requested.
        /// A job whose dependencies are pending starts when they finish.</summary>
        internal static void Start(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return;
            try
            {
                RunBeforeStart(record);
                Api->Start(record.Id);
            }
            finally { ReleaseRecordRef(record); }
        }

        /// <summary>Before the job's first participant runs (its dependencies done): deferred arrays
        /// take their lists' buffers and lengths, and a deferred job its iteration count.</summary>
        static void PrepareToRun(JobRecord record)
        {
            if (record.Reflection == null || Interlocked.Exchange(ref record.Prepared, 1) != 0) return;
            // Propagate any dirty hierarchies after dependencies finish and before read-only
            // transform job workers start reading the same hierarchy concurrently.
            if (record.TransformReadOnly && record.AdditionalData != IntPtr.Zero)
                TransformAccessArrayData.PrepareReadOnlyBeforeRun(record.AdditionalData);
            // Containers with safety checks and those without ([NativeDisableContainerSafetyRestriction]).
            foreach (var container in record.Reflection.Layout.Containers) PatchDeferred(record, container);
            foreach (var container in record.Reflection.Layout.Unchecked) PatchDeferred(record, container);
            if (record.DeferredList != null)
            {
                int length = *(int*)((byte*)record.DeferredList + IntPtr.Size);
                PrepareRanges(record, Kind.ParallelFor, ScheduleMode.Parallel, length, record.DeferredBatchSize, IntPtr.Zero);
            }
        }

        /// <summary>A deferred array takes its list's buffer and length.</summary>
        static void PatchDeferred(JobRecord record, JobLayout.Container container)
        {
            if (!container.DeferredConvert || container.BufferOffset < 0 || container.LengthOffset < 0) return;
            var buffer = *(IntPtr*)(record.Data + container.BufferOffset);
            if (((long)buffer & 1) == 0) return;
            // An UnsafeList: its element pointer, then its length.
            var list = (byte*)buffer - 1;
            int length = *(int*)(list + IntPtr.Size);
            *(IntPtr*)(record.Data + container.BufferOffset) = *(IntPtr*)list;
            *(int*)(record.Data + container.LengthOffset) = length;
            if (container.MinOffset >= 0) *(int*)(record.Data + container.MinOffset) = 0;
            if (container.MaxOffset >= 0) *(int*)(record.Data + container.MaxOffset) = length - 1;
        }

        /// <summary>Runs participant <paramref name="jobIndex"/> of a job on this thread, whose
        /// <c>JobsUtility.ThreadIndex</c> is <paramref name="threadIndex"/>.</summary>
        static void Execute(JobRecord record, int jobIndex, int threadIndex)
        {
            if (record.PrepareFailed) return;
            if (Trace.JobsOn) Trace.Jobs($"run {record.Name} #{record.Id:x} participant {jobIndex} on thread {threadIndex}");
            var previous = t_Executing;
            var previousScope = t_JobScope;
            int previousIndex = t_ThreadIndex;
            t_Executing = record;
            bool usedRootScope = previous == null;
            if (usedRootScope)
            {
                t_JobScope = t_RootJobScope ??= new Safety.TempScope(
                    blockSize: threadIndex != 0 || PlayerLoopDriver.IsMainThread ? Safety.JobTempBlockSize : 0,
                    singleThreadedOwner: true);
            }
            else
            {
                t_FreeJobScopes ??= new Stack<Safety.TempScope>();
                // A worker's or the main thread's job scope keeps a temp stack block; a thread that only
                // completes a job now and then (a pool thread) takes its temp memory from the heap, so
                // no block outlives it.
                t_JobScope = t_FreeJobScopes.TryPop(out var availableScope) ? availableScope
                    : new Safety.TempScope(blockSize: threadIndex != 0 || PlayerLoopDriver.IsMainThread ? Safety.JobTempBlockSize : 0, singleThreadedOwner: true);
            }
            // A thread that is neither a worker nor the main thread runs a job as a worker would.
            t_ThreadIndex = threadIndex != 0 || PlayerLoopDriver.IsMainThread ? threadIndex : 1;
            bool needCopy = record.Participants > 1 || record.Reflection.Layout.ThreadIndexOffsets.Count > 0;
            int size = needCopy ? Math.Max(record.Reflection.Size, 1) : 0;
            const int StackCopyLimit = 4096;
            byte* stackRaw = stackalloc byte[needCopy && size <= StackCopyLimit ? size + 15 : 0];
            byte* data = record.Data;
            byte* heapCopy = null;
            MainThreadCheck.EnterJob();
            try
            {
                if (needCopy)
                {
                    // Each participant of a parallel job works on its own copy of the job data.
                    if (size <= StackCopyLimit)
                    {
                        data = (byte*)(((nuint)stackRaw + 15) & ~(nuint)15);
                    }
                    else
                    {
                        heapCopy = (byte*)NativeMemory.AlignedAlloc((nuint)size, 16);
                        data = heapCopy;
                    }
                    Buffer.MemoryCopy(record.Data, data, size, size);
                }
                var threadIdxOffsets = record.Reflection.Layout.ThreadIndexOffsets;
                for (int ti = 0; ti < threadIdxOffsets.Count; ti++) *(int*)(data + threadIdxOffsets[ti]) = ThreadIndex;
                record.Reflection.Invoke(record.Reflection.Execute, (IntPtr)data, record.AdditionalData, record.BufferRangePatchData, (IntPtr)record.Ranges, jobIndex);
            }
            catch (Exception e)
            {
                Debug.LogException(e);
            }
            finally
            {
                t_JobScope.End();
                if (!usedRootScope) t_FreeJobScopes.Push(t_JobScope);
                if (heapCopy != null) NativeMemory.AlignedFree(heapCopy);
                MainThreadCheck.ExitJob();
                t_Executing = previous;
                t_JobScope = previousScope;
                t_ThreadIndex = previousIndex;
            }
        }

        /// <summary>After the last participant: [DeallocateOnJobCompletion] containers and the
        /// engine's completion work. Each runs even when another throws.</summary>
        static void Finish(JobRecord record)
        {
            if (Trace.JobsOn) Trace.Jobs($"finished {record.Name} #{record.Id:x}");
            foreach (var (buffer, allocator, safety) in record.Deallocations)
            {
                try
                {
                    UnsafeUtility.FreeTracked((void*)buffer, allocator);
                    AtomicSafetyHandle.Release(safety);
                }
                catch (Exception e) { Debug.LogException(e); }
            }
            try { record.OnFinished?.Invoke(); }
            catch (Exception e) { Debug.LogException(e); }
        }

        // ------------------------------------------------------------------ completion

        // Physics mutations wait for outstanding query reads without releasing the user's
        // NativeArray ownership. Only JobHandle.Complete synchronizes those safety records.
        internal static void WaitForExecution(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return;
            try { Api->Wait(record.Id); }
            finally { ReleaseRecordRef(record); }
        }

        internal static void Complete(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return;
            try
            {
                if (Api->Wait(record.Id) != 0) Flush();
                Sync(record, rootKnownDone: true);
            }
            finally { ReleaseRecordRef(record); }
        }

        internal static bool IsDone(JobRecord record) => Api->IsDone(record.Id) != 0;

        /// <summary>Whether the job has run, without sending out the waiting batch (IsCompleted sends
        /// it): a job still in the batch has not.</summary>
        internal static bool HasRun(JobHandle handle)
        {
            var record = TryFindAndRetain(handle);
            if (record == null) return true;
            try { return record.Done; }
            finally { ReleaseRecordRef(record); }
        }

        internal static bool IsCompleted(JobHandle handle)
        {
            Flush();
            var record = TryFindAndRetain(handle);
            if (record == null) return true;
            try { return record.Done; }
            finally { ReleaseRecordRef(record); }
        }

        [ThreadStatic] static Stack<JobRecord> t_SyncStack;
        [ThreadStatic] static List<JobRecord> t_SyncBatch;
        [ThreadStatic] static List<JobRecord> t_SyncWait;
        [ThreadStatic] static bool t_Syncing;

        /// <summary>The job (finished) is synced: it and its dependencies release their containers.
        /// Callers must hold a live reference to <paramref name="record"/>.</summary>
        static void Sync(JobRecord record, bool rootKnownDone = false)
        {
            if (!rootKnownDone && !record.Done)
            {
                if (Api->Wait(record.Id) != 0) Flush();
                rootKnownDone = true;
            }
            int rootPrev = Interlocked.CompareExchange(ref record.m_SyncState, 1, 0);
            if (rootPrev != 0)
            {
                if (rootPrev == 1)
                {
                    var spin = default(SpinWait);
                    while (Volatile.Read(ref record.m_SyncState) == 1) spin.SpinOnce();
                }
                return;
            }
            // Fast single-record path (no unsynced dependencies).
            if (record.Dependencies.Count == 0)
            {
                SyncSingleClaimed(record);
                return;
            }

            bool useScratch = !t_Syncing;
            var stack = useScratch ? (t_SyncStack ??= new Stack<JobRecord>(32)) : new Stack<JobRecord>(16);
            var batch = useScratch ? (t_SyncBatch ??= new List<JobRecord>(32)) : new List<JobRecord>(16);
            var waitList = useScratch ? (t_SyncWait ??= new List<JobRecord>(4)) : new List<JobRecord>(4);
            if (useScratch) t_Syncing = true;
            try
            {
                stack.Clear();
                batch.Clear();
                waitList.Clear();
                batch.Add(record);
                stack.Push(record);

                while (stack.Count > 0)
                {
                    var cur = stack.Pop();
                    var deps = cur.Dependencies;
                    for (int i = 0; i < deps.Count; i++)
                    {
                        var dep = deps[i];
                        int prev = Interlocked.CompareExchange(ref dep.m_SyncState, 1, 0);
                        if (prev == 0)
                        {
                            batch.Add(dep);
                            stack.Push(dep);
                        }
                        else if (prev == 1)
                        {
                            waitList.Add(dep);
                        }
                    }
                }

                int unpublished = batch.Count;
                try
                {
                    if (Trace.JobsOn)
                    {
                        for (int i = batch.Count - 1; i >= 0; i--)
                            Trace.Jobs($"synced {batch[i].Name} #{batch[i].Id}");
                    }

                    Safety.JobsSyncedBatch(batch);

                    lock (s_RecordsLock)
                    {
                        for (int i = 0; i < batch.Count; i++)
                            RemoveRecordLocked(batch[i].Id);
                    }

                    // Batch-return pooled ranges (lock-free on main thread, one lock elsewhere).
                    bool isMain = UseMainThreadRangesPool;
                    IntPtr[] localRanges = isMain ? (t_MainRangesPool ??= new IntPtr[PooledRangesMaxCount]) : null;
                    bool anyOverflow = false;
                    for (int i = 0; i < batch.Count; i++)
                    {
                        var ranges = batch[i].Ranges;
                        if (ranges == null) continue;
                        if (ranges->NumJobs <= PooledRangesMaxJobs)
                        {
                            if (isMain && t_MainRangesPoolCount < PooledRangesMaxCount)
                            {
                                batch[i].Ranges = null;
                                localRanges[t_MainRangesPoolCount++] = (IntPtr)ranges;
                                continue;
                            }
                            anyOverflow = true;
                        }
                        else
                        {
                            batch[i].Ranges = null;
                            NativeMemory.Free(ranges);
                        }
                    }
                    if (anyOverflow)
                    {
                        lock (s_RangesPoolLock)
                        {
                            for (int i = 0; i < batch.Count; i++)
                            {
                                var ranges = batch[i].Ranges;
                                if (ranges == null) continue;
                                batch[i].Ranges = null;
                                if (ranges->NumJobs <= PooledRangesMaxJobs && s_RangesPoolCount < PooledRangesMaxCount)
                                    s_RangesPool[s_RangesPoolCount++] = (IntPtr)ranges;
                                else
                                    NativeMemory.Free(ranges);
                            }
                        }
                    }

                    int transformCount = 0;
                    for (int i = 0; i < batch.Count; i++)
                    {
                        var rec = batch[i];
                        rec.BufferRangePatchData = IntPtr.Zero;
                        if (rec.Transform) transformCount++;
                        else rec.AdditionalData = IntPtr.Zero;
                    }
                    if (transformCount > 0)
                    {
                        // Decrement s_PendingTransformJobs BEFORE ReleaseJobData so the last draining
                        // transform job observes TransformJobsPending == false and flushes listeners.
                        Interlocked.Add(ref s_PendingTransformJobs, -transformCount);
                        for (int i = batch.Count - 1; i >= 0; i--)
                        {
                            var rec = batch[i];
                            if (!rec.Transform) continue;
                            if (rec.AdditionalData != IntPtr.Zero)
                                TransformAccessArrayData.ReleaseJobData(rec.AdditionalData);
                            rec.AdditionalData = IntPtr.Zero;
                        }
                    }

                    // Remove any rare BeforeStart entries before publishing sync completion.
                    for (int i = 0; i < batch.Count; i++)
                    {
                        var rec = batch[i];
                        if (Volatile.Read(ref rec.InBeforeStart))
                        {
                            bool removedFromBeforeStart = false;
                            lock (s_BeforeStartLock)
                            {
                                if (rec.InBeforeStart)
                                {
                                    s_BeforeStart.Remove(rec);
                                    rec.InBeforeStart = false;
                                    removedFromBeforeStart = true;
                                }
                            }
                            if (removedFromBeforeStart) ReleaseRecordRef(rec);
                        }
                    }

                    if (waitList.Count == 0)
                    {
                        // No dependencies were claimed concurrently by other threads: publish
                        // dependencies before dependents in one pass.
                        for (int i = unpublished - 1; i >= 0; i--)
                            Volatile.Write(ref batch[i].m_SyncState, 2);
                        unpublished = 0;
                    }
                    else
                    {
                        // Publish each record in `batch` only once all of its direct dependencies
                        // have reached m_SyncState == 2. Publishing minimal records immediately
                        // avoids AB-BA deadlocks across concurrent diamond DAG completions while
                        // guaranteeing no record becomes visible as synced while any dependency
                        // is still unsynced.
                        var spin = default(SpinWait);
                        while (unpublished > 0)
                        {
                            bool progressed = false;
                            for (int i = unpublished - 1; i >= 0; i--)
                            {
                                var rec = batch[i];
                                var deps = rec.Dependencies;
                                bool ready = true;
                                for (int d = 0; d < deps.Count; d++)
                                {
                                    if (Volatile.Read(ref deps[d].m_SyncState) != 2)
                                    {
                                        ready = false;
                                        break;
                                    }
                                }
                                if (ready)
                                {
                                    Volatile.Write(ref rec.m_SyncState, 2);
                                    unpublished--;
                                    if (i != unpublished)
                                    {
                                        batch[i] = batch[unpublished];
                                        batch[unpublished] = rec;
                                    }
                                    progressed = true;
                                }
                            }
                            if (!progressed) spin.SpinOnce();
                        }
                    }
                }
                finally
                {
                    // Ensure no record stays stuck in m_SyncState == 1 if an exception occurred,
                    // and release the s_Records reference held for every claimed batch entry.
                    for (int i = 0; i < unpublished; i++)
                        Volatile.Write(ref batch[i].m_SyncState, 2);
                    for (int i = 0; i < batch.Count; i++)
                        ReleaseRecordRef(batch[i]);
                }
            }
            finally
            {
                stack.Clear();
                batch.Clear();
                waitList.Clear();
                if (useScratch) t_Syncing = false;
            }
        }

        static void SyncSingleClaimed(JobRecord record)
        {
            bool removedFromBeforeStart = false;
            try
            {
                if (Trace.JobsOn) Trace.Jobs($"synced {record.Name} #{record.Id}");
                Safety.JobSynced(record);
                if (Volatile.Read(ref record.InBeforeStart))
                {
                    lock (s_BeforeStartLock)
                    {
                        if (record.InBeforeStart)
                        {
                            s_BeforeStart.Remove(record);
                            record.InBeforeStart = false;
                            removedFromBeforeStart = true;
                        }
                    }
                }
                if (record.Transform) Interlocked.Decrement(ref s_PendingTransformJobs);
                lock (s_RecordsLock) RemoveRecordLocked(record.Id);
                ReturnRanges(record.Ranges);
                record.Ranges = null;
                record.BufferRangePatchData = IntPtr.Zero;
                if (record.AdditionalData != IntPtr.Zero && record.Transform)
                    TransformAccessArrayData.ReleaseJobData(record.AdditionalData);
                record.AdditionalData = IntPtr.Zero;
            }
            finally
            {
                Volatile.Write(ref record.m_SyncState, 2);
                if (removedFromBeforeStart) ReleaseRecordRef(record);
                ReleaseRecordRef(record);
            }
        }

        internal static void CompleteAll(JobHandle* jobs, int count)
        {
            for (int i = 0; i < count; i++) Complete(jobs[i]);
        }

        /// <summary>Main thread access to transforms waits for the transform jobs, as in Unity.</summary>
        internal static void SyncTransformJobs()
        {
            if (Volatile.Read(ref s_PendingTransformJobs) == 0 || t_Executing != null || !PlayerLoopDriver.IsMainThread) return;
            bool useScratch = !t_SyncingTransforms;
            var pending = useScratch ? (t_PendingTransforms ??= new List<JobHandle>()) : new List<JobHandle>();
            if (useScratch) t_SyncingTransforms = true;
            try
            {
                pending.Clear();
                lock (s_RecordsLock)
                {
                    if (s_ActiveRecordCount > 0)
                    {
                        var slots = s_Slots;
                        int limit = Math.Min(s_MaxSlotUsed, slots.Length);
                        for (int i = 0; i < limit; i++)
                        {
                            var rec = slots[i];
                            if (rec != null && rec.Transform && !rec.Synced) pending.Add(rec.Handle);
                        }
                    }
                }
                for (int i = 0; i < pending.Count; i++) Complete(pending[i]);
            }
            finally
            {
                pending.Clear();
                if (useScratch) t_SyncingTransforms = false;
            }
        }

        internal static bool TransformJobsPending => Volatile.Read(ref s_PendingTransformJobs) != 0;

        /// <summary>Reclaims finished root job records that hold no live safety nodes (for example
        /// <c>CombineDependencies</c> handles whose inputs already synced, containerless jobs, or
        /// fire-and-forget <c>Dispose(JobHandle)</c> / <c>[DeallocateOnJobCompletion]</c> jobs).
        /// Records with any live container safety reference remain tracked until explicitly
        /// completed so missing <c>JobHandle.Complete()</c> checks continue to throw.</summary>
        internal static void ReclaimFinishedRecords()
        {
            if (!PlayerLoopDriver.IsMainThread) return;
            s_ReclaimScratch.Clear();
            lock (s_RecordsLock)
            {
                if (s_ActiveRecordCount == 0) return;
                var slots = s_Slots;
                int limit = Math.Min(s_MaxSlotUsed, slots.Length);
                for (int i = 0; i < limit; i++)
                {
                    var record = slots[i];
                    if (record != null && !record.Synced && !record.Transform && !record.InBeforeStart && Volatile.Read(ref record.RefCount) == 1)
                    {
                        Interlocked.Increment(ref record.RefCount);
                        s_ReclaimScratch.Add(record);
                    }
                }
            }
            for (int i = 0; i < s_ReclaimScratch.Count; i++)
            {
                var record = s_ReclaimScratch[i];
                s_ReclaimScratch[i] = null;
                try
                {
                    if (CanAutoReclaim(record, 0)) Sync(record, rootKnownDone: true);
                }
                finally
                {
                    ReleaseRecordRef(record);
                }
            }
            s_ReclaimScratch.Clear();
        }

        static bool CanAutoReclaim(JobRecord record, int depth)
        {
            if (record == null || record.Synced) return true;
            if (depth > 64 || record.Transform || record.InBeforeStart || Volatile.Read(ref record.BeforeStart) != null)
                return false;
            if (!record.Done || Safety.IsHoldingAnyNode(record)) return false;
            var deps = record.Dependencies;
            for (int i = 0; i < deps.Count; i++)
                if (!CanAutoReclaim(deps[i], depth + 1)) return false;
            return true;
        }

        internal static int ActiveRecordCountForTests
        {
            get { lock (s_RecordsLock) return s_ActiveRecordCount; }
        }
    }
}
