using System;
using System.Collections;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Linq.Expressions;
using System.Reflection;
using System.Runtime.CompilerServices;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>Runtime state for a started coroutine, referenced by <see cref="Coroutine.m_Ptr"/>.</summary>
    internal sealed class CoroutineState
    {
        internal enum WaitKind : byte
        {
            NextFrame = 0,
            FixedUpdate = 1,
            EndOfFrame = 2,
            Seconds = 3,
            CoroutineState = 4,
            CoroutineHandle = 5,
            Custom = 6,
            AsyncOp = 7,
        }

        internal IntPtr Handle;
        internal MonoBehaviour Owner;
        internal string MethodName;
        // Most coroutines never yield a nested IEnumerator; keep the active top inline and
        // lazily allocate the nested stack only when pushed.
        internal IEnumerator Top;
        Stack<IEnumerator> m_Nested;
        internal IEnumerator Root;
        internal CoroutineState Prev;
        internal CoroutineState Next;
        internal CoroutineState OwnerPrev;
        internal CoroutineState OwnerNext;
        internal bool InRunning;
        internal bool InOwnerList;
        internal bool Done;
        internal bool NativeAlive;
        internal bool ManagedAlive;
        internal bool InPool;
        internal int AwaitCount;
        internal WaitKind Kind;
        internal CoroutineState Waiter;
        object m_Waiting;
        FrameTimedWait m_Timed;
        int m_WaitFrame;
        internal int m_WaitVersion;

        internal object Waiting => m_Waiting;
        internal FrameTimedWait Timed => m_Timed;
        internal int WaitFrame => m_WaitFrame;

        static WaitKind ClassifyWait(object waiting) => waiting switch
        {
            WaitForFixedUpdate => WaitKind.FixedUpdate,
            WaitForEndOfFrame => WaitKind.EndOfFrame,
            WaitForSeconds => WaitKind.Seconds,
            CoroutineState => WaitKind.CoroutineState,
            Coroutine => WaitKind.CoroutineHandle,
            CustomYieldInstruction => WaitKind.Custom,
            AsyncOperation => WaitKind.AsyncOp,
            _ => WaitKind.NextFrame,
        };

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void SetWaitKind(WaitKind newKind)
        {
            var oldKind = Kind;
            if (oldKind == newKind) return;
            Kind = newKind;
            if (InRunning) Coroutines.OnWaitKindChanged(oldKind, newKind);
        }

        /// <summary>Snapshots the active IEnumerator call stack from bottom (Root) to top (active).
        /// Called ONLY during explicit PlayMode checkpoint capture (zero per-frame overhead).</summary>
        internal IEnumerator[] SnapshotStack()
        {
            if (Top == null) return Array.Empty<IEnumerator>();
            if (m_Nested == null || m_Nested.Count == 0)
                return new[] { Top };
            var nestedArr = m_Nested.ToArray(); // top-of-nested to bottom (Root)
            var result = new IEnumerator[nestedArr.Length + 1];
            for (int i = 0; i < nestedArr.Length; i++)
                result[i] = nestedArr[nestedArr.Length - 1 - i];
            result[nestedArr.Length] = Top;
            return result;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        void ReleaseAwaitedTarget()
        {
            if (Kind == WaitKind.CoroutineState && m_Waiting is CoroutineState prevOther)
            {
                if (ReferenceEquals(prevOther.Waiter, this))
                    prevOther.Waiter = null;
                prevOther.AwaitCount--;
                if (prevOther.Done && prevOther.AwaitCount == 0)
                    Coroutines.TryRecycle(prevOther);
            }
            else if (Kind == WaitKind.AsyncOp && m_Waiting is AsyncOperation prevOp)
            {
                if (ReferenceEquals(prevOp.WaiterInternal, this))
                    prevOp.WaiterInternal = null;
            }
        }

        /// <summary>Restores the IEnumerator call stack and wait condition on a freshly allocated shell.
        /// Called ONLY during explicit PlayMode checkpoint restore.</summary>
        internal void RestoreRuntimeState(IEnumerator[] stack, object waiting, FrameTimedWait timed, int waitFrame)
        {
            ReleaseAwaitedTarget();
            Root = stack[0];
            Top = stack[stack.Length - 1];
            if (stack.Length > 1)
            {
                m_Nested ??= new Stack<IEnumerator>(stack.Length - 1);
                m_Nested.Clear();
                for (int i = 0; i < stack.Length - 1; i++)
                    m_Nested.Push(stack[i]);
            }
            else
            {
                m_Nested?.Clear();
            }
            m_Waiting = waiting;
            m_Timed = timed;
            m_WaitFrame = waitFrame;
            m_WaitVersion++;
            SetWaitKind(ClassifyWait(waiting));
            if (waiting is CoroutineState other) other.AwaitCount++;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void PushNested(IEnumerator nested)
        {
            (m_Nested ??= new Stack<IEnumerator>(2)).Push(Top);
            Top = nested;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal bool PopTop()
        {
            if (m_Nested != null && m_Nested.Count > 0)
            {
                Top = m_Nested.Pop();
                return true;
            }
            Top = null;
            return false;
        }

        internal void Finish(bool resumeWaiter = false)
        {
            if (Done) return;
            ReleaseAwaitedTarget();
            Done = true;
            NativeAlive = false;
            Top = null;
            m_Nested?.Clear();
            m_Waiting = null;
            m_WaitVersion++;
            Root = null;
            Coroutines.Unlink(this);
            Kind = WaitKind.NextFrame;
            Coroutines.OnNativeFinished(this);
            var waiter = Waiter;
            Waiter = null;
            if (resumeWaiter && waiter != null && !waiter.Done)
                Coroutines.Resume(waiter, this);
            Coroutines.TryRecycle(this);
        }

        internal void Wait(object instruction)
        {
            ReleaseAwaitedTarget();
            m_WaitFrame = Time.s_FrameCount;
            m_WaitVersion++;
            if (instruction == null)
            {
                m_Waiting = null;
                SetWaitKind(WaitKind.NextFrame);
                return;
            }
            switch (instruction)
            {
                case WaitForSeconds seconds:
                    m_Waiting = instruction;
                    m_Timed = FrameTimedWait.Start(seconds.m_Seconds);
                    SetWaitKind(WaitKind.Seconds);
                    break;
                case WaitForFixedUpdate _:
                    m_Waiting = instruction;
                    SetWaitKind(WaitKind.FixedUpdate);
                    break;
                case WaitForEndOfFrame _:
                    m_Waiting = instruction;
                    SetWaitKind(WaitKind.EndOfFrame);
                    break;
                case CustomYieldInstruction _:
                    m_Waiting = instruction;
                    SetWaitKind(WaitKind.Custom);
                    break;
                case AsyncOperation operation when Compat.YieldWrapperMarshallingMeasured && operation.m_Ptr == IntPtr.Zero:
                    // A bare AsyncOperation with zero m_Ptr waits one frame without throwing
                    // (Unity 6000.0.71f1, tests/projects/yieldmarshalling).
                    m_Waiting = null;
                    SetWaitKind(WaitKind.NextFrame);
                    break;
                case AsyncOperation operation:
                    m_Waiting = operation;
                    SetWaitKind(WaitKind.AsyncOp);
                    if (!operation.IsDoneNoPump && (operation.WaiterInternal == null || operation.WaiterInternal.Done))
                        operation.WaiterInternal = this;
                    break;
                case CoroutineState other:
                    m_Waiting = other;
                    other.AwaitCount++;
                    SetWaitKind(WaitKind.CoroutineState);
                    if (Compat.YieldWrapperMarshallingMeasured && !other.Done && (other.Waiter == null || other.Waiter.Done))
                        other.Waiter = this;
                    break;
                case Coroutine _:
                    m_Waiting = instruction;
                    SetWaitKind(WaitKind.CoroutineHandle);
                    break;
                default:
                    m_Waiting = instruction;
                    SetWaitKind(WaitKind.NextFrame);
                    break;
            }
        }

        internal bool IsWaitingFor(object instruction) => ReferenceEquals(m_Waiting, instruction);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal bool ReadyIn(Coroutines.Phase phase, int frame, double now)
        {
            switch (Kind)
            {
                case WaitKind.NextFrame:
                    return phase == Coroutines.Phase.Update && frame > m_WaitFrame;
                case WaitKind.Seconds:
                    return phase == Coroutines.Phase.Update && frame > m_Timed.Frame && now >= m_Timed.Until;
                case WaitKind.FixedUpdate:
                    return phase == Coroutines.Phase.FixedUpdate;
                case WaitKind.EndOfFrame:
                    return phase == Coroutines.Phase.EndOfFrame;
                case WaitKind.CoroutineState:
                    return phase == Coroutines.Phase.Update && ((CoroutineState)m_Waiting).Done;
                case WaitKind.CoroutineHandle:
                    return phase == Coroutines.Phase.Update && (Coroutines.Find(((Coroutine)m_Waiting).m_Ptr)?.Done ?? true);
                case WaitKind.AsyncOp:
                    return phase == Coroutines.Phase.Update && ((AsyncOperation)m_Waiting).IsDoneNoPump;
                case WaitKind.Custom:
                {
                    if (phase != Coroutines.Phase.Update || frame <= m_WaitFrame) return false;
                    var custom = (CustomYieldInstruction)m_Waiting;
                    int version = m_WaitVersion;
                    try { return !custom.keepWaiting && !Done && m_WaitVersion == version; }
                    catch (Exception e) { Debug.LogException(e, Owner); return !Done && m_WaitVersion == version; }
                }
                default:
                    return phase == Coroutines.Phase.Update && frame > m_WaitFrame;
            }
        }

        internal bool ReadyIn(Coroutines.Phase phase) => ReadyIn(phase, Time.s_FrameCount, Time.s_Time);
    }

    /// <summary>
    /// Coroutines with Unity's timing: a routine runs at once until its first yield; `null` and
    /// unknown values resume after the next Update; WaitForSeconds as <see cref="FrameTimedWait"/>
    /// says (checked after Update); WaitForFixedUpdate after the physics step; WaitForEndOfFrame after rendering; a
    /// Coroutine or nested IEnumerator when it finishes, in the next frame at the earliest when it
    /// ends without waiting; AsyncOperation when done (the first routine to yield a running one
    /// as it completes, the others after the next Update); a CustomYieldInstruction when keepWaiting
    /// turns false, checked when yielded and then each frame, in the next frame at the earliest. Routines stop when their behaviour is
    /// destroyed or its GameObject deactivated, not when the behaviour is disabled.
    /// </summary>
    internal static class Coroutines
    {
        // Runtime packing observed by tests/projects/yieldlayouts and tests/projects/yieldmarshalling;
        // the metadata exceptions retain the selected release's default-packing discrepancy.
        internal const int YieldWrapperPacking = 8;
        internal enum Phase
        {
            Update,
            FixedUpdate,
            EndOfFrame,
        }

        // Intrusive doubly-linked list of active coroutines: O(1) append, unlink, and move-to-tail
        // without O(N^2) List.Remove scans or RemoveAll passes. Implements IList so test fixtures
        // that save/clear/restore `s_Running` via reflection keep working unchanged.
        static readonly RunningList s_Running = new RunningList();
        // Reused by Run (the player loop's coroutine points, never nested).
        static readonly List<CoroutineState> s_Scan = new List<CoroutineState>();
        static readonly List<(CoroutineState State, int WaitVersion)> s_Due = new List<(CoroutineState, int)>();
        static readonly Stack<CoroutineState> s_StatePool = new Stack<CoroutineState>(64);
        static readonly List<CoroutineState> s_DeferredPool = new List<CoroutineState>();
        static readonly Stack<List<IEnumerator>> s_EnteredPool = new Stack<List<IEnumerator>>(4);
        const int MaxStatePoolSize = 512;
        static int s_RunDepth;

        sealed class RunningList : IList
        {
            internal CoroutineState Head;
            internal CoroutineState Tail;
            internal int CountValue;
            internal int FixedUpdateCount;
            internal int EndOfFrameCount;
            internal int CustomCount;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            void AdjustKind(CoroutineState.WaitKind kind, int delta)
            {
                if (kind == CoroutineState.WaitKind.FixedUpdate) FixedUpdateCount += delta;
                else if (kind == CoroutineState.WaitKind.EndOfFrame) EndOfFrameCount += delta;
                else if (kind == CoroutineState.WaitKind.Custom) CustomCount += delta;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void OnKindChanged(CoroutineState.WaitKind oldKind, CoroutineState.WaitKind newKind)
            {
                AdjustKind(oldKind, -1);
                AdjustKind(newKind, 1);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            static void LinkOwner(CoroutineState state)
            {
                var owner = state.Owner;
                if (owner == null || state.InOwnerList) return;
                var head = owner.m_CoroutinesHead;
                state.OwnerPrev = null;
                state.OwnerNext = head;
                if (head != null) head.OwnerPrev = state;
                owner.m_CoroutinesHead = state;
                state.InOwnerList = true;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            static void UnlinkOwner(CoroutineState state)
            {
                if (!state.InOwnerList) return;
                var prev = state.OwnerPrev;
                var next = state.OwnerNext;
                if (prev != null) prev.OwnerNext = next;
                else if (state.Owner != null && ReferenceEquals(state.Owner.m_CoroutinesHead, state))
                    state.Owner.m_CoroutinesHead = next;
                if (next != null) next.OwnerPrev = prev;
                state.OwnerPrev = null;
                state.OwnerNext = null;
                state.InOwnerList = false;
            }

            internal void AppendTail(CoroutineState state)
            {
                if (state.InRunning) return;
                state.Prev = Tail;
                state.Next = null;
                if (Tail != null) Tail.Next = state;
                else Head = state;
                Tail = state;
                state.InRunning = true;
                CountValue++;
                AdjustKind(state.Kind, 1);
                LinkOwner(state);
            }

            internal void Unlink(CoroutineState state)
            {
                if (!state.InRunning)
                {
                    if (state.InOwnerList) UnlinkOwner(state);
                    return;
                }
                var prev = state.Prev;
                var next = state.Next;
                if (prev != null) prev.Next = next;
                else Head = next;
                if (next != null) next.Prev = prev;
                else Tail = prev;
                state.Prev = null;
                state.Next = null;
                state.InRunning = false;
                CountValue--;
                AdjustKind(state.Kind, -1);
                UnlinkOwner(state);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void MoveToTail(CoroutineState state)
            {
                if (!state.InRunning)
                {
                    AppendTail(state);
                    return;
                }
                if (ReferenceEquals(Tail, state)) return;
                var prev = state.Prev;
                var next = state.Next;
                if (prev != null) prev.Next = next;
                else Head = next;
                if (next != null) next.Prev = prev;
                state.Prev = Tail;
                state.Next = null;
                if (Tail != null) Tail.Next = state;
                else Head = state;
                Tail = state;
            }

            public void Clear()
            {
                for (var c = Head; c != null;)
                {
                    var next = c.Next;
                    c.Prev = null;
                    c.Next = null;
                    c.InRunning = false;
                    UnlinkOwner(c);
                    c = next;
                }
                Head = null;
                Tail = null;
                CountValue = 0;
                FixedUpdateCount = 0;
                EndOfFrameCount = 0;
                CustomCount = 0;
            }

            public int Count => CountValue;
            public bool IsFixedSize => false;
            public bool IsReadOnly => false;
            public bool IsSynchronized => false;
            public object SyncRoot => this;

            public int Add(object value)
            {
                if (value is CoroutineState state) AppendTail(state);
                return CountValue - 1;
            }

            public bool Contains(object value) => value is CoroutineState state && state.InRunning;

            public int IndexOf(object value)
            {
                int i = 0;
                for (var c = Head; c != null; c = c.Next, i++)
                    if (ReferenceEquals(c, value)) return i;
                return -1;
            }

            public void Remove(object value)
            {
                if (value is CoroutineState state) Unlink(state);
            }

            public void RemoveAt(int index)
            {
                int i = 0;
                for (var c = Head; c != null; c = c.Next, i++)
                {
                    if (i == index) { Unlink(c); return; }
                }
                throw new ArgumentOutOfRangeException(nameof(index));
            }

            public void Insert(int index, object value) => Add(value);

            public object this[int index]
            {
                get
                {
                    int i = 0;
                    for (var c = Head; c != null; c = c.Next, i++)
                        if (i == index) return c;
                    throw new ArgumentOutOfRangeException(nameof(index));
                }
                set => throw new NotSupportedException();
            }

            public void CopyTo(Array array, int index)
            {
                int i = index;
                for (var c = Head; c != null; c = c.Next)
                    array.SetValue(c, i++);
            }

            public IEnumerator GetEnumerator()
            {
                var snapshot = new CoroutineState[CountValue];
                CopyTo(snapshot, 0);
                return snapshot.GetEnumerator();
            }
        }

        internal static void Unlink(CoroutineState state) => s_Running.Unlink(state);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void OnWaitKindChanged(CoroutineState.WaitKind oldKind, CoroutineState.WaitKind newKind) =>
            s_Running.OnKindChanged(oldKind, newKind);

        static CoroutineState RentState(MonoBehaviour owner, IEnumerator routine, string methodName)
        {
            CoroutineState state;
            if (s_StatePool.Count > 0)
            {
                state = s_StatePool.Pop();
                state.InPool = false;
                state.Handle = IntPtr.Zero;
                state.Owner = owner;
                state.MethodName = methodName;
                state.Root = routine;
                state.Top = routine;
                state.Done = false;
                state.NativeAlive = true;
                state.ManagedAlive = false;
                state.AwaitCount = 0;
                state.Kind = CoroutineState.WaitKind.NextFrame;
                state.Waiter = null;
                return state;
            }
            return new CoroutineState { Owner = owner, MethodName = methodName, Root = routine, Top = routine, NativeAlive = true };
        }

        internal static void TryRecycle(CoroutineState state)
        {
            if (state.InPool || !state.Done || state.AwaitCount > 0 || state.InRunning || state.InOwnerList) return;
            state.Owner = null;
            state.MethodName = null;
            state.Handle = IntPtr.Zero;
            if (s_RunDepth > 0)
            {
                if (s_DeferredPool.Count < MaxStatePoolSize)
                {
                    state.InPool = true;
                    s_DeferredPool.Add(state);
                }
                return;
            }
            if (s_StatePool.Count < MaxStatePoolSize)
            {
                state.InPool = true;
                s_StatePool.Push(state);
            }
        }

        static readonly object s_HandleLock = new object();
        static readonly Dictionary<IntPtr, CoroutineState> s_ByPtr = new Dictionary<IntPtr, CoroutineState>();
        static long s_NextHandle = 1;

        internal static CoroutineState Find(IntPtr ptr)
        {
            if (ptr == IntPtr.Zero) return null;
            lock (s_HandleLock)
                return s_ByPtr.TryGetValue(ptr, out var state) ? state : null;
        }

        internal static void Release(IntPtr ptr)
        {
            if (ptr == IntPtr.Zero) return;
            lock (s_HandleLock)
            {
                if (!s_ByPtr.TryGetValue(ptr, out var state)) return;
                state.ManagedAlive = false;
                if (!state.NativeAlive) s_ByPtr.Remove(ptr);
            }
        }

        internal static void OnNativeFinished(CoroutineState state)
        {
            var handle = state.Handle;
            if (handle == IntPtr.Zero) return;
            state.Handle = IntPtr.Zero;
            state.ManagedAlive = false;
            lock (s_HandleLock)
                s_ByPtr.Remove(handle);
        }

        static bool BelongsToDomain(CoroutineState state, System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (state == null) return false;
            if (oldContext == null) return true;
            if (state.Owner is not null && GameDomain.BelongsTo(state.Owner.GetType(), oldContext)) return true;
            if (state.Root != null && GameDomain.BelongsTo(state.Root.GetType(), oldContext)) return true;
            if (state.Top != null && GameDomain.BelongsTo(state.Top.GetType(), oldContext)) return true;
            return false;
        }

        internal static void ClearDomainState(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            for (var c = s_Running.Head; c != null;)
            {
                var next = c.Next;
                if (BelongsToDomain(c, oldContext))
                {
                    c.Finish();
                    c.Owner = null;
                }
                c = next;
            }
            s_Scan.Clear();
            s_Due.Clear();
            s_StatePool.Clear();
            s_DeferredPool.Clear();
            s_EnteredPool.Clear();
            lock (s_HandleLock)
            {
                if (s_ByPtr.Count > 0)
                {
                    List<(IntPtr Key, CoroutineState State)> remove = null;
                    foreach (var pair in s_ByPtr)
                    {
                        if (BelongsToDomain(pair.Value, oldContext))
                            (remove ??= new List<(IntPtr, CoroutineState)>()).Add((pair.Key, pair.Value));
                    }
                    if (remove != null)
                    {
                        for (int i = 0; i < remove.Count; i++)
                        {
                            var (key, state) = remove[i];
                            state.Finish();
                            state.Owner = null;
                            s_ByPtr.Remove(key);
                        }
                    }
                }
            }
            Invokes.ClearDomainState(oldContext);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static void ExitRunDepth()
        {
            s_RunDepth--;
            if (s_RunDepth == 0 && s_DeferredPool.Count > 0)
            {
                for (int i = 0; i < s_DeferredPool.Count; i++)
                {
                    if (s_StatePool.Count < MaxStatePoolSize)
                        s_StatePool.Push(s_DeferredPool[i]);
                }
                s_DeferredPool.Clear();
            }
        }

        internal static Coroutine Start(MonoBehaviour owner, IEnumerator routine, string methodName)
        {
            var state = RentState(owner, routine, methodName);
            s_Running.AppendTail(state);
            s_RunDepth++;
            try
            {
                Step(state);
                if (state.Done)
                    return null;
                IntPtr handle;
                lock (s_HandleLock)
                {
                    handle = new IntPtr(s_NextHandle++);
                    state.Handle = handle;
                    state.ManagedAlive = true;
                    s_ByPtr[handle] = state;
                }
                return Coroutine.Create(handle);
            }
            finally
            {
                ExitRunDepth();
            }
        }

        internal static void Stop(MonoBehaviour owner, IEnumerator routine)
        {
            if (owner == null) return;
            for (var c = owner.m_CoroutinesHead; c != null;)
            {
                var next = c.OwnerNext;
                if (c.Top != null && c.Root == routine)
                    c.Finish();
                c = next;
            }
        }

        internal static void Stop(MonoBehaviour owner, Coroutine routine)
        {
            var state = Find(routine.m_Ptr);
            if (state == null) return;
            if (Compat.YieldWrapperMarshallingMeasured || ReferenceEquals(state.Owner, owner))
                state.Finish();
        }

        internal static void StopByName(MonoBehaviour owner, string methodName)
        {
            if (owner == null) return;
            for (var c = owner.m_CoroutinesHead; c != null;)
            {
                var next = c.OwnerNext;
                if (c.MethodName == methodName)
                    c.Finish();
                c = next;
            }
        }

        internal static int ActiveCount => s_Running.CountValue;

        /// <summary>Snapshots all currently active coroutines in exact scheduler resume order (Head -> Tail).
        /// Called ONLY during explicit PlayMode checkpoint capture (zero per-frame overhead).</summary>
        internal static void SnapshotActive(List<CoroutineState> dst)
        {
            dst.Clear();
            for (var c = s_Running.Head; c != null; c = c.Next)
            {
                if (!c.Done) dst.Add(c);
            }
        }

        /// <summary>Allocates a CoroutineState shell + native handle for PlayMode checkpoint restore
        /// without stepping or enqueuing it yet.</summary>
        internal static Coroutine CreateRestoredShell(MonoBehaviour owner, string methodName, out CoroutineState state)
        {
            state = new CoroutineState
            {
                Owner = owner,
                MethodName = methodName,
                NativeAlive = true,
            };
            lock (s_HandleLock)
            {
                state.Handle = new IntPtr(s_NextHandle++);
                state.ManagedAlive = true;
                s_ByPtr[state.Handle] = state;
            }
            return Coroutine.Create(state.Handle);
        }

        /// <summary>Enqueues a populated restored CoroutineState into the live scheduler tail to preserve
        /// exact captured resume order.</summary>
        internal static void EnqueueRestored(CoroutineState state)
        {
            if (state == null || state.Done) return;
            s_Running.AppendTail(state);
        }

        /// <summary>Cleans up an unused restored shell if deserialization of that coroutine failed.</summary>
        internal static void DiscardRestoredShell(CoroutineState state)
        {
            if (state == null) return;
            state.Finish();
        }

        internal static int StopAllActive()
        {
            int count = 0;
            for (var c = s_Running.Head; c != null;)
            {
                var next = c.Next;
                c.Finish();
                count++;
                c = next;
            }
            return count;
        }

        internal static void StopAll(MonoBehaviour owner)
        {
            if (owner == null) return;
            for (var c = owner.m_CoroutinesHead; c != null;)
            {
                var next = c.OwnerNext;
                c.Finish();
                c = next;
            }
        }

        /// <summary>Advances the routine until it yields something to wait for, or ends.</summary>
        static void Step(CoroutineState c)
        {
            // Nested routines entered during this step: one that ends before ever waiting lets its
            // parent go on only in the next frame (measured: an IEnumerator that ends at once, a
            // finished WaitUntil). Keep first two inline to avoid per-step heap allocations.
            IEnumerator entered0 = null;
            IEnumerator entered1 = null;
            List<IEnumerator> enteredOverflow = null;
            try
            {
                while (!c.Done)
                {
                    if (c.Owner.m_Destroyed)
                    {
                        c.Finish();
                        return;
                    }
                    var top = c.Top;
                    bool moved = false;
                    try
                    {
                        unsafe { SetupCoroutine.InvokeMoveNext(top, (IntPtr)(&moved)); }
                    }
                    catch (Exception e)
                    {
                        Debug.LogException(e, c.Owner);
                        c.Finish();
                        return;
                    }
                    // The routine may have stopped itself (StopCoroutine, StopAllCoroutines, Destroy).
                    if (c.Done) return;
                    if (!moved)
                    {
                        if (!c.PopTop())
                        {
                            c.Finish(resumeWaiter: Compat.YieldWrapperMarshallingMeasured);
                            return;
                        }
                        if (ReferenceEquals(entered0, top) || ReferenceEquals(entered1, top) ||
                            (enteredOverflow != null && ContainsRef(enteredOverflow, top)))
                        {
                            c.Wait(null);
                            return;
                        }
                        continue; // the parent routine resumes at once
                    }
                    var current = top.Current;
                    if (current == null)
                    {
                        c.Wait(null);
                        return;
                    }
                    if (current is CustomYieldInstruction custom)
                    {
                        // Checked at once, as the nested routine it is; then each frame.
                        bool waiting;
                        try { waiting = custom.keepWaiting; }
                        catch (Exception e) { Debug.LogException(e, c.Owner); waiting = false; }
                        c.Wait(waiting ? custom : null);
                        return;
                    }
                    if (current is IEnumerator nested)
                    {
                        if (entered0 == null) entered0 = nested;
                        else if (entered1 == null) entered1 = nested;
                        else
                        {
                            if (enteredOverflow == null)
                                enteredOverflow = s_EnteredPool.Count > 0 ? s_EnteredPool.Pop() : new List<IEnumerator>(4);
                            enteredOverflow.Add(nested);
                        }
                        c.PushNested(nested);
                        continue;
                    }
                    if (current is Coroutine yieldedCoroutine)
                    {
                        var target = Find(yieldedCoroutine.m_Ptr);
                        if (Compat.YieldWrapperMarshallingMeasured)
                        {
                            if (yieldedCoroutine.m_Ptr == IntPtr.Zero)
                            {
                                c.Wait(null);
                                return;
                            }
                            if (target == null || target.Done)
                                continue;
                            c.Wait(target);
                            return;
                        }
                        c.Wait(target ?? (object)yieldedCoroutine);
                        return;
                    }
                    c.Wait(current);
                    return;
                }
            }
            finally
            {
                if (enteredOverflow != null)
                {
                    enteredOverflow.Clear();
                    if (s_EnteredPool.Count < 8) s_EnteredPool.Push(enteredOverflow);
                }
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static bool ContainsRef(List<IEnumerator> list, IEnumerator target)
        {
            for (int i = 0; i < list.Count; i++)
                if (ReferenceEquals(list[i], target)) return true;
            return false;
        }

        /// <summary>Resumes routines whose wait is over, for the phase of the frame that just ran.</summary>
        /// <summary>Routines resume in the order they last began to wait (measured: one that
        /// yielded during Update goes before one that yielded later, in the coroutine phase).</summary>
        internal static void Run(Phase phase)
        {
            if (s_Running.CountValue == 0) return;
            if (phase == Phase.FixedUpdate && s_Running.FixedUpdateCount == 0) return;
            if (phase == Phase.EndOfFrame && s_Running.EndOfFrameCount == 0) return;

            int frame = Time.s_FrameCount;
            double now = Time.s_Time;
            var due = s_Due;
            due.Clear();
            s_RunDepth++;
            try
            {
                if (s_Running.CustomCount == 0 || phase != Phase.Update)
                {
                    // No CustomYieldInstruction.keepWaiting callbacks can execute during this scan,
                    // so s_Running cannot be mutated — walk directly without snapshotting into s_Scan.
                    for (var c = s_Running.Head; c != null; c = c.Next)
                    {
                        if (c.Done) continue;
                        if (c.ReadyIn(phase, frame, now))
                            due.Add((c, c.m_WaitVersion));
                    }
                }
                else
                {
                    // A snapshot: a wait's check (keepWaiting) may complete an operation, whose waiting
                    // routine then resumes and moves in the running list.
                    s_Scan.Clear();
                    for (var node = s_Running.Head; node != null; node = node.Next)
                        s_Scan.Add(node);
                    for (int i = 0; i < s_Scan.Count; i++)
                    {
                        var c = s_Scan[i];
                        if (c.Done) continue;
                        int version = c.m_WaitVersion;
                        if (c.ReadyIn(phase, frame, now) && !c.Done && c.m_WaitVersion == version)
                            due.Add((c, version));
                    }
                    s_Scan.Clear();
                }

                for (int i = 0; i < due.Count; i++)
                {
                    var (c, version) = due[i];
                    if (c.Done || c.m_WaitVersion != version) continue;
                    Step(c);
                    // Waiting again: it goes behind the routines already waiting.
                    if (!c.Done) s_Running.MoveToTail(c);
                }
            }
            finally
            {
                s_Scan.Clear();
                due.Clear();
                ExitRunDepth();
            }
        }

        /// <summary>A routine waiting for <paramref name="operation"/> resumes now, as it completes
        /// (wherever in the frame that is), and then waits behind the routines already waiting.</summary>
        internal static void Resume(CoroutineState c, object operation)
        {
            if (c.Done || !c.IsWaitingFor(operation)) return;
            s_RunDepth++;
            try
            {
                Step(c);
                if (!c.Done) s_Running.MoveToTail(c);
            }
            finally
            {
                ExitRunDepth();
            }
        }

        internal static void Reset()
        {
            s_Running.Clear();
            s_StatePool.Clear();
            s_DeferredPool.Clear();
            s_EnteredPool.Clear();
            lock (s_HandleLock)
                s_ByPtr.Clear();
        }

        internal static double WaitTimeoutClock(WaitTimeoutMode mode) =>
            mode == WaitTimeoutMode.InGameTime ? Time.timeAsDouble : Time.realtimeSinceStartupAsDouble;

        internal static double ComputeWaitTimeoutDeadline(TimeSpan timeout, Action onTimeout, WaitTimeoutMode timeoutMode)
        {
            if (Compat.YieldWrapperMarshallingMeasured)
            {
                if (timeoutMode == WaitTimeoutMode.InGameTime && !Application.isPlaying)
                    throw new ArgumentException("InGameTime mode is not supported in Editor in edit mode", nameof(timeoutMode));
                if (timeout <= TimeSpan.Zero)
                    throw new ArgumentException("Timeout must be greater than zero", nameof(timeout));
                if (onTimeout == null)
                    throw new ArgumentNullException(nameof(onTimeout), "Timeout callback must be specified");
                return WaitTimeoutClock(timeoutMode) + timeout.TotalSeconds;
            }
            double deadline = WaitTimeoutClock(timeoutMode) + timeout.TotalSeconds;
            return deadline == -1.0 ? Math.BitDecrement(-1.0) : deadline;
        }

        internal static bool WaitTimeoutExpired(double maxExecutionTime, WaitTimeoutMode mode, Action onTimeout)
        {
            double now = WaitTimeoutClock(mode);
            bool expired = Compat.YieldWrapperMarshallingMeasured ? now > maxExecutionTime : now >= maxExecutionTime;
            if (!expired) return false;
            onTimeout?.Invoke();
            return true;
        }
    }

    /// <summary>
    /// A wait of scaled seconds: a coroutine's WaitForSeconds and Awaitable.WaitForSecondsAsync. It
    /// counts from the time of the frame it starts in, also when it starts in a fixed step (where
    /// Time.time reads the fixed clock), and it is over at the first check in a later frame whose time
    /// has reached that start plus the delay. So no such wait ends in the frame that started it, not
    /// even a zero or negative one. Unity 6000.0 documents for WaitForSeconds that the coroutine
    /// continues "on the first frame after 't' seconds has passed"; the start point is measured
    /// (6000.0.71f1, tests/projects/waitforseconds: at 0.125 s per frame, 0 and -1 s resume one
    /// frame later and 0.3 s three frames later wherever in the frame they start; a 0.2 s wait
    /// started in a 250 ms frame resumes in the next frame, so a long frame does not move the start).
    /// </summary>
    internal readonly struct FrameTimedWait
    {
        readonly int m_Frame;
        readonly double m_Until;

        FrameTimedWait(int frame, double until)
        {
            m_Frame = frame;
            m_Until = until;
        }

        /// <summary>Starts now; safe off the main thread (an awaitable may be created there).</summary>
        internal static FrameTimedWait Start(float seconds) => new FrameTimedWait(Time.s_FrameCount, Time.s_Time + seconds);

        internal static FrameTimedWait FromAbsolute(int frame, double until) => new FrameTimedWait(frame, until);

        internal int Frame => m_Frame;
        internal double Until => m_Until;

        internal bool IsOver => Time.s_FrameCount > m_Frame && Time.s_Time >= m_Until;
    }

    /// <summary>Invoke and InvokeRepeating. The measured release schedules from the earlier of
    /// the fixed and frame clocks, checks the current clock after each fixed step, Update and
    /// LateUpdate, and retains the original cadence of late repeats
    /// (6000.0.71f1, tests/projects/invokesteps).</summary>
    internal static class Invokes
    {
        internal readonly struct CompiledInvoke
        {
            internal const byte ModeFallback = 0;
            internal const byte ModeAction = 1;
            internal const byte ModeEnumerator = 2;

            internal readonly Action<MonoBehaviour> Action;
            internal readonly Func<MonoBehaviour, IEnumerator> Enumerator;
            internal readonly byte Mode;

            internal CompiledInvoke(Action<MonoBehaviour> action)
            {
                Action = action;
                Enumerator = null;
                Mode = ModeAction;
            }

            internal CompiledInvoke(Func<MonoBehaviour, IEnumerator> enumerator)
            {
                Action = null;
                Enumerator = enumerator;
                Mode = ModeEnumerator;
            }
        }

        internal sealed class Entry
        {
            internal MonoBehaviour Target;
            internal string Method;
            internal double Time;
            internal float Repeat;
            internal bool Cancelled;
            internal long CreatedCheck;
            internal long Sequence;
            internal int EntryIndex = -1;
            internal bool InQueue;
            internal bool Deferred;
            internal bool Executing;
            internal Entry OwnerPrev;
            internal Entry OwnerNext;
            internal bool InOwnerList;
            internal CompiledInvoke Invoker;
        }

        sealed class PriorityComparer : IComparer<(double Time, long Sequence)>
        {
            internal static readonly PriorityComparer Instance = new PriorityComparer();

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public int Compare((double Time, long Sequence) x, (double Time, long Sequence) y)
            {
                if (x.Time < y.Time) return -1;
                if (x.Time > y.Time) return 1;
                if (double.IsNaN(x.Time)) return double.IsNaN(y.Time) ? x.Sequence.CompareTo(y.Sequence) : -1;
                if (double.IsNaN(y.Time)) return 1;
                return x.Sequence.CompareTo(y.Sequence);
            }
        }

        // Implements IList so test fixtures saving/clearing/restoring `s_Entries` via reflection
        // keep owner links and queue sync intact automatically.
        sealed class EntryList : IList
        {
            internal readonly List<Entry> Items = new List<Entry>();

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal static void LinkOwner(Entry e)
            {
                var owner = e.Target;
                if (owner == null || e.InOwnerList) return;
                var head = owner.m_InvokesHead;
                e.OwnerPrev = null;
                e.OwnerNext = head;
                if (head != null) head.OwnerPrev = e;
                owner.m_InvokesHead = e;
                e.InOwnerList = true;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal static void UnlinkOwner(Entry e)
            {
                if (!e.InOwnerList) return;
                var prev = e.OwnerPrev;
                var next = e.OwnerNext;
                if (prev != null) prev.OwnerNext = next;
                else if (e.Target != null && ReferenceEquals(e.Target.m_InvokesHead, e))
                    e.Target.m_InvokesHead = next;
                if (next != null) next.OwnerPrev = prev;
                e.OwnerPrev = null;
                e.OwnerNext = null;
                e.InOwnerList = false;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void AddInternal(Entry e)
            {
                e.EntryIndex = Items.Count;
                Items.Add(e);
                LinkOwner(e);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void RemoveSwap(Entry e)
            {
                int idx = e.EntryIndex;
                if (idx >= 0)
                {
                    int last = Items.Count - 1;
                    if (idx != last)
                    {
                        var moved = Items[last];
                        Items[idx] = moved;
                        moved.EntryIndex = idx;
                    }
                    Items.RemoveAt(last);
                    e.EntryIndex = -1;
                }
                UnlinkOwner(e);
            }

            internal void ClearInternal()
            {
                for (int i = 0; i < Items.Count; i++)
                {
                    var e = Items[i];
                    e.EntryIndex = -1;
                    UnlinkOwner(e);
                }
                Items.Clear();
            }

            public int Count => Items.Count;
            public bool IsFixedSize => false;
            public bool IsReadOnly => false;
            public bool IsSynchronized => false;
            public object SyncRoot => this;

            public void Clear()
            {
                ClearInternal();
                s_ExternalMutated = true;
            }

            public int Add(object value)
            {
                if (value is Entry e)
                {
                    AddInternal(e);
                    s_ExternalMutated = true;
                }
                return Items.Count - 1;
            }

            public bool Contains(object value) => value is Entry e && e.EntryIndex >= 0 && e.EntryIndex < Items.Count && ReferenceEquals(Items[e.EntryIndex], e);

            public int IndexOf(object value) => value is Entry e && Contains(e) ? e.EntryIndex : -1;

            public void Remove(object value)
            {
                if (value is Entry e && Contains(e))
                {
                    RemoveSwap(e);
                    s_ExternalMutated = true;
                }
            }

            public void RemoveAt(int index)
            {
                RemoveSwap(Items[index]);
                s_ExternalMutated = true;
            }

            public void Insert(int index, object value) => Add(value);

            public object this[int index]
            {
                get => Items[index];
                set => throw new NotSupportedException();
            }

            public void CopyTo(Array array, int index)
            {
                for (int i = 0; i < Items.Count; i++)
                    array.SetValue(Items[i], index + i);
            }

            public IEnumerator GetEnumerator() => Items.GetEnumerator();
        }

        static readonly EntryList s_Entries = new EntryList();
        static readonly PriorityQueue<Entry, (double Time, long Sequence)> s_Due =
            new PriorityQueue<Entry, (double, long)>(PriorityComparer.Instance);
        static readonly List<Entry> s_DeferredRequeue = new List<Entry>();
        static readonly Stack<Entry> s_EntryPool = new Stack<Entry>(64);
        static readonly ConcurrentDictionary<(Type, string), CompiledInvoke> s_InvokeCache =
            new ConcurrentDictionary<(Type, string), CompiledInvoke>();
        const int MaxEntryPoolSize = 512;
        static long s_Check, s_Sequence;
        static int s_CancelledInQueue;
        static bool s_ExternalMutated;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static (double Time, long Sequence) Priority(Entry entry) => (entry.Time, entry.Sequence);

        static CompiledInvoke ResolveInvoker(Type type, string methodName)
        {
            if (string.IsNullOrEmpty(methodName) || !RuntimeFeature.IsDynamicCodeSupported)
                return default;
            return s_InvokeCache.GetOrAdd((type, methodName), static key =>
            {
                var method = ScriptMessages.Find(key.Item1, key.Item2, Type.EmptyTypes);
                if (method == null || method.IsStatic || method.ContainsGenericParameters)
                    return default;
                var ret = method.ReturnType;
                if (ret.IsByRef || ret.IsPointer || ret.IsByRefLike || ret.IsFunctionPointer)
                    return default;
                var target = Expression.Parameter(typeof(MonoBehaviour), "target");
                var instance = Expression.Convert(target, method.DeclaringType);
                var call = Expression.Call(instance, method);
                if (typeof(IEnumerator).IsAssignableFrom(ret))
                {
                    var body = ret == typeof(IEnumerator) ? (Expression)call : Expression.Convert(call, typeof(IEnumerator));
                    return new CompiledInvoke(Expression.Lambda<Func<MonoBehaviour, IEnumerator>>(body, target).Compile());
                }
                if (ret == typeof(void))
                    return new CompiledInvoke(Expression.Lambda<Action<MonoBehaviour>>(call, target).Compile());
                if (ret.IsSealed || ret.IsValueType)
                {
                    var body = Expression.Block(typeof(void), call);
                    return new CompiledInvoke(Expression.Lambda<Action<MonoBehaviour>>(body, target).Compile());
                }
                return default;
            });
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static void TryRecycle(Entry e)
        {
            if (e.Executing || e.InQueue || e.Deferred || e.EntryIndex >= 0 || e.InOwnerList) return;
            e.Target = null;
            e.Method = null;
            e.Invoker = default;
            if (s_EntryPool.Count < MaxEntryPoolSize) s_EntryPool.Push(e);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static void InvokeTarget(Entry e)
        {
            var inv = e.Invoker;
            if (inv.Mode == CompiledInvoke.ModeAction)
            {
                try { inv.Action(e.Target); }
                catch (Exception ex) { Debug.LogException(ex, e.Target); }
                return;
            }
            if (inv.Mode == CompiledInvoke.ModeEnumerator)
            {
                IEnumerator routine = null;
                try { routine = inv.Enumerator(e.Target); }
                catch (Exception ex) { Debug.LogException(ex, e.Target); }
                if (routine != null && e.Target.IsActiveAndEnabledNoThrow)
                    Coroutines.Start(e.Target, routine, e.Method);
                return;
            }
            if (!Messaging.TryCall(e.Target, e.Method, null, out _))
                Debug.LogError($"Trying to Invoke method: {e.Target.GetType().Name}.{e.Method} couldn't be called.", e.Target);
        }

        internal static void Schedule(MonoBehaviour target, string method, float delay, float repeat)
        {
            MainThreadCheck.Check("InvokeDelayed");
            var entry = s_EntryPool.Count > 0 ? s_EntryPool.Pop() : new Entry();
            entry.Target = target;
            entry.Method = method;
            entry.Time = (Compat.InvokeTimingMeasured ? Math.Min(UnityEngine.Time.s_Time, UnityEngine.Time.s_FixedTime)
                : UnityEngine.Time.TimeAsDoubleNoCheck) + Math.Max(0f, delay);
            entry.Repeat = repeat;
            entry.Cancelled = false;
            entry.CreatedCheck = s_Check;
            entry.Sequence = ++s_Sequence;
            entry.Deferred = false;
            entry.Executing = false;
            entry.Invoker = target != null ? ResolveInvoker(target.GetType(), method) : default;
            s_Entries.AddInternal(entry);
            // Reserve when scheduling, so repeat delivery and rebuilding the queue do not allocate.
            s_Due.EnsureCapacity(s_Entries.Items.Count + s_CancelledInQueue);
            entry.InQueue = true;
            s_Due.Enqueue(entry, Priority(entry));
        }

        internal static void Cancel(MonoBehaviour target, string method)
        {
            if (target == null) return;
            for (var e = target.m_InvokesHead; e != null;)
            {
                var next = e.OwnerNext;
                if (method == null || e.Method == method)
                {
                    if (!e.Cancelled)
                    {
                        e.Cancelled = true;
                        if (e.InQueue) s_CancelledInQueue++;
                    }
                    s_Entries.RemoveSwap(e);
                    TryRecycle(e);
                }
                e = next;
            }
        }

        internal static bool IsInvoking(MonoBehaviour target, string method)
        {
            if (target == null) return false;
            for (var e = target.m_InvokesHead; e != null; e = e.OwnerNext)
            {
                if (!e.Cancelled && (method == null || e.Method == method))
                    return true;
            }
            return false;
        }

        static void DiscardCancelledHeads()
        {
            while (s_Due.TryPeek(out var entry, out _) && entry.Cancelled)
            {
                s_Due.Dequeue();
                entry.InQueue = false;
                if (s_CancelledInQueue > 0) s_CancelledInQueue--;
                TryRecycle(entry);
            }
        }

        static void RebuildQueue()
        {
            s_Due.Clear();
            s_CancelledInQueue = 0;
            var items = s_Entries.Items;
            int write = 0;
            for (int i = 0; i < items.Count; i++)
            {
                var e = items[i];
                if (!e.Cancelled)
                {
                    e.EntryIndex = write;
                    items[write++] = e;
                    e.InQueue = true;
                    e.Deferred = false;
                    s_Due.Enqueue(e, Priority(e));
                }
                else
                {
                    e.EntryIndex = -1;
                    e.InQueue = false;
                    EntryList.UnlinkOwner(e);
                    TryRecycle(e);
                }
            }
            if (write < items.Count) items.RemoveRange(write, items.Count - write);
            s_ExternalMutated = false;
        }

        internal static void Run()
        {
            var items = s_Entries.Items;
            if (items.Count == 0)
            {
                if (s_Due.Count > 0)
                {
                    while (s_Due.TryDequeue(out var dead, out _))
                    {
                        dead.InQueue = false;
                        TryRecycle(dead);
                    }
                }
                s_CancelledInQueue = 0;
                s_ExternalMutated = false;
                return;
            }
            if (s_ExternalMutated)
                RebuildQueue();

            double now = UnityEngine.Time.TimeAsDoubleNoCheck;
            bool measured = Compat.InvokeTimingMeasured;
            long check = ++s_Check;

            while (s_Due.TryPeek(out var e, out var priority) && !(priority.Time > now))
            {
                s_Due.Dequeue();
                e.InQueue = false;
                if (e.Cancelled)
                {
                    if (s_CancelledInQueue > 0) s_CancelledInQueue--;
                    TryRecycle(e);
                    continue;
                }
                if (e.CreatedCheck == check)
                {
                    e.Deferred = true;
                    s_DeferredRequeue.Add(e);
                    continue;
                }
                if (e.Target.m_Destroyed)
                {
                    e.Cancelled = true;
                    s_Entries.RemoveSwap(e);
                    TryRecycle(e);
                    continue;
                }
                // Non-finite deadlines remain pending until cancelled; they must not enter a
                // repeat traversal that cannot advance to a later deadline.
                if (measured && !double.IsFinite(e.Time))
                {
                    e.Deferred = true;
                    s_DeferredRequeue.Add(e);
                    continue;
                }
                // Delivery walks the due calls in deadline order. A repeat inserted behind the
                // next pending call can be visited again; one inserted before it waits for the
                // next check. With a single late repeat this gives one call per check.
                DiscardCancelledHeads();
                bool hasNext = s_Due.TryPeek(out _, out var next);
                bool recycleAfterCall = false;
                if (measured)
                {
                    if (e.Repeat > 0f)
                    {
                        e.Time += e.Repeat;
                        e.Sequence = ++s_Sequence;
                        if (hasNext && PriorityComparer.Instance.Compare((e.Time, e.Sequence), next) >= 0)
                        {
                            e.InQueue = true;
                            s_Due.Enqueue(e, (e.Time, e.Sequence));
                        }
                        else
                        {
                            e.Deferred = true;
                            s_DeferredRequeue.Add(e);
                        }
                    }
                    else
                    {
                        e.Cancelled = true;
                        s_Entries.RemoveSwap(e);
                        recycleAfterCall = true;
                    }
                }
                if (e.Target.m_GameObject.ActiveInHierarchyNoThrow)
                {
                    e.Executing = true;
                    try { InvokeTarget(e); }
                    finally { e.Executing = false; }
                }
                if (!measured)
                {
                    if (e.Repeat > 0f && !e.Cancelled)
                    {
                        e.Time += e.Repeat;
                        e.Deferred = true;
                        s_DeferredRequeue.Add(e);
                    }
                    else
                    {
                        if (!e.Cancelled)
                        {
                            e.Cancelled = true;
                            s_Entries.RemoveSwap(e);
                        }
                        recycleAfterCall = true;
                    }
                }
                if (recycleAfterCall) TryRecycle(e);
            }

            if (s_DeferredRequeue.Count > 0)
            {
                for (int i = 0; i < s_DeferredRequeue.Count; i++)
                {
                    var d = s_DeferredRequeue[i];
                    d.Deferred = false;
                    if (!d.Cancelled)
                    {
                        d.InQueue = true;
                        s_Due.Enqueue(d, Priority(d));
                    }
                    else
                    {
                        TryRecycle(d);
                    }
                }
                s_DeferredRequeue.Clear();
            }

            // Periodically compact dead cancelled entries if churn left many tombstones in s_Due.
            if (s_CancelledInQueue >= 64 && s_CancelledInQueue * 2 >= s_Due.Count)
                RebuildQueue();
        }

        internal static void ClearDomainState(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (oldContext == null)
            {
                Reset();
                return;
            }
            var items = s_Entries.Items;
            for (int i = items.Count - 1; i >= 0; i--)
            {
                var e = items[i];
                if (e.Target != null && (e.Target.m_Destroyed || GameDomain.BelongsTo(e.Target.GetType(), oldContext)))
                {
                    if (!e.Cancelled)
                    {
                        e.Cancelled = true;
                        if (e.InQueue) s_CancelledInQueue++;
                    }
                    s_Entries.RemoveSwap(e);
                }
            }
            s_EntryPool.Clear();
            foreach (var key in s_InvokeCache.Keys)
            {
                if (GameDomain.BelongsTo(key.Item1, oldContext))
                    s_InvokeCache.TryRemove(key, out _);
            }
            if (s_CancelledInQueue > 0) RebuildQueue();
        }

        internal static void Reset()
        {
            s_Entries.ClearInternal();
            s_Due.Clear();
            s_DeferredRequeue.Clear();
            s_EntryPool.Clear();
            s_InvokeCache.Clear();
            s_Check = s_Sequence = 0;
            s_CancelledInQueue = 0;
            s_ExternalMutated = false;
        }

    }
}

namespace UnityEngine
{
    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public sealed partial class Coroutine : YieldInstruction
    {
        internal IntPtr m_Ptr;

        Coroutine() { }

        internal static Coroutine Create(IntPtr ptr)
        {
            var c = new Coroutine { m_Ptr = ptr };
            // Coroutines.OnNativeFinished removes finished handles from s_ByPtr immediately,
            // so the finalizer never needs to run for normal handles.
            GC.SuppressFinalize(c);
            return c;
        }

        ~Coroutine()
        {
            ReleaseCoroutine(m_Ptr);
        }

        static void ReleaseCoroutine(IntPtr ptr) => Unbound.Runtime.Coroutines.Release(ptr);

        internal static partial class BindingsMarshaller
        {
            public static IntPtr ConvertToNative(Coroutine coroutine) => coroutine.m_Ptr;
        }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public partial class YieldInstruction
    {
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public sealed partial class WaitForSeconds : YieldInstruction
    {
        internal float m_Seconds;

        public WaitForSeconds(float seconds)
        {
            m_Seconds = seconds;
        }
    }

    public sealed partial class WaitForFixedUpdate : YieldInstruction
    {
    }

    public sealed partial class WaitForEndOfFrame : YieldInstruction
    {
    }

    public abstract partial class CustomYieldInstruction : IEnumerator
    {
        public abstract bool keepWaiting { get; }

        [Unbound.EditorFaithful("Unity's answer: a custom yield instruction has no current value")]
        public object Current => null;

        public bool MoveNext() => keepWaiting;

        [Unbound.EditorFaithful("Unity's base Reset does nothing too")]
        public virtual void Reset() { }
    }

    public partial class WaitForSecondsRealtime : CustomYieldInstruction
    {
        public float waitTime { get; set; }

        float m_WaitUntilTime = -1f;

        internal float WaitUntilTime
        {
            get => m_WaitUntilTime;
            set => m_WaitUntilTime = value;
        }

        public override bool keepWaiting
        {
            get
            {
                if (m_WaitUntilTime < 0f)
                    m_WaitUntilTime = Time.realtimeSinceStartup + waitTime;
                bool wait = Time.realtimeSinceStartup < m_WaitUntilTime;
                if (!wait) Reset();
                return wait;
            }
        }

        public WaitForSecondsRealtime(float time)
        {
            waitTime = time;
        }

        public override void Reset()
        {
            m_WaitUntilTime = -1f;
        }
    }

    public sealed partial class WaitUntil : CustomYieldInstruction
    {
        readonly Func<bool> m_Predicate;
        readonly Action m_TimeoutCallback;
        readonly WaitTimeoutMode m_TimeoutMode;
        readonly double m_MaxExecutionTime = -1;

        internal Func<bool> Predicate => m_Predicate;
        internal Action TimeoutCallback => m_TimeoutCallback;
        internal WaitTimeoutMode TimeoutMode => m_TimeoutMode;
        internal double MaxExecutionTime => m_MaxExecutionTime;

        internal WaitUntil(Func<bool> predicate, Action timeoutCallback, WaitTimeoutMode timeoutMode, double maxExecutionTime)
        {
            m_Predicate = predicate;
            m_TimeoutCallback = timeoutCallback;
            m_TimeoutMode = timeoutMode;
            m_MaxExecutionTime = maxExecutionTime;
        }

        public override bool keepWaiting
        {
            get
            {
                if (m_MaxExecutionTime == -1)
                    return !m_Predicate();
                if (Unbound.Runtime.Coroutines.WaitTimeoutExpired(m_MaxExecutionTime, m_TimeoutMode, m_TimeoutCallback))
                    return false;
                return !m_Predicate();
            }
        }

        public WaitUntil(Func<bool> predicate)
        {
            m_Predicate = predicate;
        }

        public WaitUntil(Func<bool> predicate, TimeSpan timeout, Action onTimeout, WaitTimeoutMode timeoutMode = WaitTimeoutMode.Realtime)
            : this(predicate)
        {
            m_MaxExecutionTime = Unbound.Runtime.Coroutines.ComputeWaitTimeoutDeadline(timeout, onTimeout, timeoutMode);
            m_TimeoutCallback = onTimeout;
            m_TimeoutMode = timeoutMode;
        }
    }

    public sealed partial class WaitWhile : CustomYieldInstruction
    {
        readonly Func<bool> m_Predicate;
        readonly Action m_TimeoutCallback;
        readonly WaitTimeoutMode m_TimeoutMode;
        readonly double m_MaxExecutionTime = -1;

        internal Func<bool> Predicate => m_Predicate;
        internal Action TimeoutCallback => m_TimeoutCallback;
        internal WaitTimeoutMode TimeoutMode => m_TimeoutMode;
        internal double MaxExecutionTime => m_MaxExecutionTime;

        internal WaitWhile(Func<bool> predicate, Action timeoutCallback, WaitTimeoutMode timeoutMode, double maxExecutionTime)
        {
            m_Predicate = predicate;
            m_TimeoutCallback = timeoutCallback;
            m_TimeoutMode = timeoutMode;
            m_MaxExecutionTime = maxExecutionTime;
        }

        public override bool keepWaiting
        {
            get
            {
                if (m_MaxExecutionTime == -1)
                    return m_Predicate();
                if (Unbound.Runtime.Coroutines.WaitTimeoutExpired(m_MaxExecutionTime, m_TimeoutMode, m_TimeoutCallback))
                    return false;
                return m_Predicate();
            }
        }

        public WaitWhile(Func<bool> predicate)
        {
            m_Predicate = predicate;
        }

        public WaitWhile(Func<bool> predicate, TimeSpan timeout, Action onTimeout, WaitTimeoutMode timeoutMode = WaitTimeoutMode.Realtime)
            : this(predicate)
        {
            m_MaxExecutionTime = Unbound.Runtime.Coroutines.ComputeWaitTimeoutDeadline(timeout, onTimeout, timeoutMode);
            m_TimeoutCallback = onTimeout;
            m_TimeoutMode = timeoutMode;
        }
    }

}
