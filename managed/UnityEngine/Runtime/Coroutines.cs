using System;
using System.Collections;
using System.Collections.Generic;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>Runtime state for a started coroutine, referenced by <see cref="Coroutine.m_Ptr"/>.</summary>
    internal sealed class CoroutineState
    {
        internal IntPtr Handle;
        internal MonoBehaviour Owner;
        internal string MethodName;
        internal readonly Stack<IEnumerator> Stack = new Stack<IEnumerator>();
        internal IEnumerator Root;
        internal bool Done;
        internal bool NativeAlive;
        internal bool ManagedAlive;
        internal CoroutineState Waiter;
        object m_Waiting;
        FrameTimedWait m_Timed;
        int m_WaitFrame;

        internal void Finish(bool resumeWaiter = false)
        {
            if (Done) return;
            Done = true;
            NativeAlive = false;
            Stack.Clear();
            m_Waiting = null;
            Root = null;
            Coroutines.OnNativeFinished(this);
            var waiter = Waiter;
            Waiter = null;
            if (resumeWaiter && waiter != null && !waiter.Done)
                Coroutines.Resume(waiter, this);
        }

        internal void Wait(object instruction)
        {
            m_WaitFrame = Time.frameCount;
            switch (instruction)
            {
                case WaitForSeconds seconds:
                    m_Waiting = instruction;
                    m_Timed = FrameTimedWait.Start(seconds.m_Seconds);
                    break;
                case AsyncOperation operation when Compat.YieldWrapperMarshallingMeasured && operation.m_Ptr == IntPtr.Zero:
                    // A bare AsyncOperation with zero m_Ptr waits one frame without throwing
                    // (Unity 6000.0.71f1, tests/projects/yieldmarshalling).
                    m_Waiting = null;
                    break;
                case AsyncOperation operation:
                    m_Waiting = operation;
                    if (!operation.isDone && (operation.WaiterInternal == null || operation.WaiterInternal.Done))
                        operation.WaiterInternal = this;
                    break;
                case CoroutineState other:
                    m_Waiting = other;
                    if (Compat.YieldWrapperMarshallingMeasured && !other.Done && (other.Waiter == null || other.Waiter.Done))
                        other.Waiter = this;
                    break;
                default:
                    m_Waiting = instruction;
                    break;
            }
        }

        internal bool IsWaitingFor(object instruction) => ReferenceEquals(m_Waiting, instruction);

        internal bool ReadyIn(Coroutines.Phase phase)
        {
            switch (m_Waiting)
            {
                case WaitForFixedUpdate _:
                    return phase == Coroutines.Phase.FixedUpdate;
                case WaitForEndOfFrame _:
                    return phase == Coroutines.Phase.EndOfFrame;
                case WaitForSeconds _:
                    return phase == Coroutines.Phase.Update && m_Timed.IsOver;
                case CoroutineState other:
                    return phase == Coroutines.Phase.Update && other.Done;
                case Coroutine otherHandle:
                    return phase == Coroutines.Phase.Update && (Coroutines.Find(otherHandle.m_Ptr)?.Done ?? true);
                case CustomYieldInstruction custom:
                    if (phase != Coroutines.Phase.Update || Time.frameCount <= m_WaitFrame) return false;
                    try { return !custom.keepWaiting; }
                    catch (Exception e) { Debug.LogException(e, Owner); return true; }
                case AsyncOperation operation:
                    return phase == Coroutines.Phase.Update && operation.isDone;
                default:
                    // null and anything else: the next frame's Update phase.
                    return phase == Coroutines.Phase.Update && Time.frameCount > m_WaitFrame;
            }
        }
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

        static readonly List<CoroutineState> s_Running = new List<CoroutineState>();
        // Reused by Run (the player loop's coroutine points, never nested).
        static readonly List<CoroutineState> s_Scan = new List<CoroutineState>();
        static readonly List<CoroutineState> s_Due = new List<CoroutineState>();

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
            if (state.Handle == IntPtr.Zero) return;
            lock (s_HandleLock)
            {
                if (!state.ManagedAlive) s_ByPtr.Remove(state.Handle);
            }
        }

        internal static Coroutine Start(MonoBehaviour owner, IEnumerator routine, string methodName)
        {
            var state = new CoroutineState { Owner = owner, MethodName = methodName, Root = routine, NativeAlive = true };
            state.Stack.Push(routine);
            s_Running.Add(state);
            Step(state);
            if (state.Done)
            {
                s_Running.Remove(state);
                return null;
            }
            lock (s_HandleLock)
            {
                state.Handle = new IntPtr(s_NextHandle++);
                state.ManagedAlive = true;
                s_ByPtr[state.Handle] = state;
            }
            return Coroutine.Create(state.Handle);
        }

        internal static void Stop(MonoBehaviour owner, IEnumerator routine)
        {
            foreach (var c in s_Running)
                if (c.Owner == (object)owner && c.Stack.Count > 0 && c.Root == routine)
                    c.Finish();
        }

        internal static void Stop(MonoBehaviour owner, Coroutine routine)
        {
            var state = Find(routine.m_Ptr);
            if (state == null) return;
            if (Compat.YieldWrapperMarshallingMeasured || state.Owner == (object)owner)
                state.Finish();
        }

        internal static void StopByName(MonoBehaviour owner, string methodName)
        {
            foreach (var c in s_Running)
                if (c.Owner == (object)owner && c.MethodName == methodName)
                    c.Finish();
        }

        internal static void StopAll(MonoBehaviour owner)
        {
            foreach (var c in s_Running)
                if (c.Owner == (object)owner)
                    c.Finish();
        }

        /// <summary>Advances the routine until it yields something to wait for, or ends.</summary>
        static void Step(CoroutineState c)
        {
            // Nested routines entered during this step: one that ends before ever waiting lets its
            // parent go on only in the next frame (measured: an IEnumerator that ends at once, a
            // finished WaitUntil).
            HashSet<IEnumerator> enteredNow = null;
            while (!c.Done)
            {
                if (c.Owner.m_Destroyed)
                {
                    c.Finish();
                    return;
                }
                var top = c.Stack.Peek();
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
                    c.Stack.Pop();
                    if (c.Stack.Count == 0)
                    {
                        c.Finish(resumeWaiter: Compat.YieldWrapperMarshallingMeasured);
                        return;
                    }
                    if (enteredNow != null && enteredNow.Contains(top))
                    {
                        c.Wait(null);
                        return;
                    }
                    continue; // the parent routine resumes at once
                }
                var current = top.Current;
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
                    (enteredNow ??= new HashSet<IEnumerator>(ReferenceEqualityComparer.Instance)).Add(nested);
                    c.Stack.Push(nested);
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

        /// <summary>Resumes routines whose wait is over, for the phase of the frame that just ran.</summary>
        /// <summary>Routines resume in the order they last began to wait (measured: one that
        /// yielded during Update goes before one that yielded later, in the coroutine phase).</summary>
        internal static void Run(Phase phase)
        {
            var due = s_Due;
            due.Clear();
            // A snapshot: a wait's check (keepWaiting) may complete an operation, whose waiting
            // routine then resumes and moves in s_Running.
            s_Scan.Clear();
            s_Scan.AddRange(s_Running);
            foreach (var c in s_Scan)
                if (!c.Done && c.ReadyIn(phase)) due.Add(c);
            s_Scan.Clear();
            foreach (var c in due)
            {
                if (c.Done) continue;
                Step(c);
                // Waiting again: it goes behind the routines already waiting.
                s_Running.Remove(c);
                if (!c.Done) s_Running.Add(c);
            }
            due.Clear();
            s_Running.RemoveAll(s_IsDone);
        }

        static readonly Predicate<CoroutineState> s_IsDone = c => c.Done;

        /// <summary>A routine waiting for <paramref name="operation"/> resumes now, as it completes
        /// (wherever in the frame that is), and then waits behind the routines already waiting.</summary>
        internal static void Resume(CoroutineState c, object operation)
        {
            if (c.Done || !c.IsWaitingFor(operation)) return;
            Step(c);
            s_Running.Remove(c);
            if (!c.Done) s_Running.Add(c);
        }

        internal static void Reset()
        {
            s_Running.Clear();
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

        internal bool IsOver => Time.s_FrameCount > m_Frame && Time.s_Time >= m_Until;
    }

    /// <summary>Invoke and InvokeRepeating. The measured release schedules from the earlier of
    /// the fixed and frame clocks, checks the current clock after each fixed step, Update and
    /// LateUpdate, and retains the original cadence of late repeats
    /// (6000.0.71f1, tests/projects/invokesteps).</summary>
    internal static class Invokes
    {
        sealed class Entry
        {
            internal MonoBehaviour Target;
            internal string Method;
            internal double Time;
            internal float Repeat;
            internal bool Cancelled;
            internal long CreatedCheck;
            internal long Sequence;
        }

        static readonly List<Entry> s_Entries = new List<Entry>();
        static readonly PriorityQueue<Entry, (double Time, long Sequence)> s_Due = new PriorityQueue<Entry, (double, long)>();
        static long s_Check, s_Sequence;

        static (double Time, long Sequence) Priority(Entry entry) => (entry.Time, entry.Sequence);

        internal static void Schedule(MonoBehaviour target, string method, float delay, float repeat)
        {
            MainThreadCheck.Check("InvokeDelayed");
            var entry = new Entry
            {
                Target = target,
                Method = method,
                Time = (Compat.InvokeTimingMeasured ? Math.Min(UnityEngine.Time.s_Time, UnityEngine.Time.s_FixedTime)
                    : UnityEngine.Time.TimeAsDoubleNoCheck) + Math.Max(0f, delay),
                Repeat = repeat,
                CreatedCheck = s_Check,
                Sequence = ++s_Sequence,
            };
            s_Entries.Add(entry);
            // Reserve when scheduling, so repeat delivery and rebuilding the queue do not allocate.
            s_Due.EnsureCapacity(s_Entries.Count);
            s_Due.Enqueue(entry, Priority(entry));
        }

        internal static void Cancel(MonoBehaviour target, string method)
        {
            foreach (var e in s_Entries)
                if (e.Target == (object)target && (method == null || e.Method == method))
                    e.Cancelled = true;
        }

        internal static bool IsInvoking(MonoBehaviour target, string method)
        {
            foreach (var e in s_Entries)
                if (!e.Cancelled && e.Target == (object)target && (method == null || e.Method == method))
                    return true;
            return false;
        }

        static void DiscardCancelledHeads()
        {
            while (s_Due.TryPeek(out var entry, out _) && entry.Cancelled) s_Due.Dequeue();
        }

        internal static void Run()
        {
            double now = UnityEngine.Time.TimeAsDoubleNoCheck;
            bool measured = Compat.InvokeTimingMeasured;
            long check = ++s_Check;
            while (s_Due.TryPeek(out var e, out var priority) && !(priority.Time > now))
            {
                s_Due.Dequeue();
                if (e.Cancelled || e.CreatedCheck == check) continue;
                if (e.Target.m_Destroyed) { e.Cancelled = true; continue; }
                // Non-finite deadlines remain pending until cancelled; they must not enter a
                // repeat traversal that cannot advance to a later deadline.
                if (measured && !double.IsFinite(e.Time)) continue;
                // Delivery walks the due calls in deadline order. A repeat inserted behind the
                // next pending call can be visited again; one inserted before it waits for the
                // next check. With a single late repeat this gives one call per check.
                DiscardCancelledHeads();
                bool hasNext = s_Due.TryPeek(out _, out var next);
                if (measured)
                {
                    if (e.Repeat > 0f)
                    {
                        e.Time += e.Repeat;
                        e.Sequence = ++s_Sequence;
                        if (hasNext && Comparer<(double, long)>.Default.Compare(Priority(e), next) >= 0)
                            s_Due.Enqueue(e, Priority(e));
                    }
                    else e.Cancelled = true;
                }
                if (e.Target.m_GameObject.activeInHierarchy)
                {
                    if (!Messaging.TryCall(e.Target, e.Method, null, out _))
                        Debug.LogError($"Trying to Invoke method: {e.Target.GetType().Name}.{e.Method} couldn't be called.", e.Target);
                }
                if (!measured)
                {
                    if (e.Repeat > 0f) e.Time += e.Repeat;
                    else e.Cancelled = true;
                }
            }
            // Include repeats skipped by the traversal and calls scheduled by callbacks; discard
            // cancelled calls immediately, including ones with far-future deadlines.
            s_Entries.RemoveAll(e => e.Cancelled);
            s_Due.Clear();
            foreach (var e in s_Entries) s_Due.Enqueue(e, Priority(e));
        }

        internal static void Reset()
        {
            s_Entries.Clear();
            s_Due.Clear();
            s_Check = s_Sequence = 0;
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

        internal static Coroutine Create(IntPtr ptr) => new Coroutine { m_Ptr = ptr };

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
