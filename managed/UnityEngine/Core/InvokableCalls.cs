using System;
using System.Buffers;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;

namespace UnityEngine.Events
{
    // How a UnityEvent calls its listeners, as Unity's own classes do: each listener is an invokable
    // call around a delegate, the event keeps them in an InvokableCallList and its Invoke goes over
    // that list's executing calls. The frames of these methods are Unity's in stack texts
    // (Unbound.UnityFrame: the listener's exception lists InvokableCall.Invoke and UnityEvent.Invoke
    // with their places in Unity's source, matches the Unity 6000.0.71f1 Editor,
    // tests/projects/eventstacks), so none of them may be inlined.

    internal abstract partial class BaseInvokableCall
    {
        protected BaseInvokableCall() { }

        protected BaseInvokableCall(object target, MethodInfo function)
        {
            if (function == null) throw new ArgumentNullException(nameof(function));
            if (function.IsStatic)
            {
                if (target != null) throw new ArgumentException("target must be null");
            }
            else if (target == null) throw new ArgumentNullException(nameof(target));
        }

        public abstract void Invoke(object[] args);

        /// <summary>True when <see cref="Invoke(object[])"/> ignores its argument array (fixed-argument
        /// persistent calls), allowing typed UnityEvent.Invoke overloads to dispatch without boxing.</summary>
        internal virtual bool IgnoresArgs => false;

        protected static void ThrowOnInvalidArg<T>(object arg)
        {
            if (arg != null && !(arg is T))
                throw new ArgumentException(string.Format("Passed argument 'args[0]' is of the wrong type. Type:{0} Expected:{1}", arg.GetType(), typeof(T)));
        }

        /// <summary>Whether the delegate may run: not when its target is a destroyed UnityEngine.Object.</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        protected static bool AllowInvoke(Delegate @delegate)
        {
            object target = @delegate.Target;
            if (target == null) return true;
            if (target is Object unityObject) return !unityObject.m_Destroyed || unityObject != null;
            return true;
        }

        public abstract bool Find(object targetObj, MethodInfo method);

        internal virtual bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) => false;

        /// <summary>Whether a call's delegate is the method on the target. A listener added as null
        /// has none: looking it up throws NullReferenceException, as in Unity (matches the Unity
        /// 6000.0.71f1 Editor, tests/projects/editorapi connection.unregister).</summary>
        internal static bool Same(Delegate @delegate, object targetObj, MethodInfo method) =>
            @delegate.Target == targetObj && @delegate.Method.Equals(method);
    }

    internal partial class InvokableCall : BaseInvokableCall
    {
        UnityAction Delegate;

        public InvokableCall(object target, MethodInfo theFunction) : base(target, theFunction) =>
            Delegate = (UnityAction)System.Delegate.CreateDelegate(typeof(UnityAction), target, theFunction);

        public InvokableCall(UnityAction action) => Delegate = action;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args)
        {
            if (AllowInvoke(Delegate)) Delegate();
        }

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public void Invoke()
        {
            if (AllowInvoke(Delegate)) Delegate();
        }

        public override bool Find(object targetObj, MethodInfo method) => Same(Delegate, targetObj, method);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            Unbound.Runtime.GameDomain.BelongsTo(Delegate, oldContext);
    }

    internal partial class InvokableCall<T1> : BaseInvokableCall
    {
        protected UnityAction<T1> Delegate;

        public InvokableCall(object target, MethodInfo theFunction) : base(target, theFunction) =>
            Delegate = (UnityAction<T1>)System.Delegate.CreateDelegate(typeof(UnityAction<T1>), target, theFunction);

        public InvokableCall(UnityAction<T1> action) => Delegate = action;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args)
        {
            if (args.Length != 1) throw new ArgumentException("Passed argument 'args' is invalid size. Expected size is 1");
            ThrowOnInvalidArg<T1>(args[0]);
            if (AllowInvoke(Delegate)) Delegate((T1)args[0]);
        }

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public virtual void Invoke(T1 args0)
        {
            if (AllowInvoke(Delegate)) Delegate(args0);
        }

        public override bool Find(object targetObj, MethodInfo method) => Same(Delegate, targetObj, method);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            Unbound.Runtime.GameDomain.BelongsTo(Delegate, oldContext);
    }

    internal partial class InvokableCall<T1, T2> : BaseInvokableCall
    {
        protected UnityAction<T1, T2> Delegate;

        public InvokableCall(object target, MethodInfo theFunction) : base(target, theFunction) =>
            Delegate = (UnityAction<T1, T2>)System.Delegate.CreateDelegate(typeof(UnityAction<T1, T2>), target, theFunction);

        public InvokableCall(UnityAction<T1, T2> action) => Delegate = action;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args)
        {
            if (args.Length != 2) throw new ArgumentException("Passed argument 'args' is invalid size. Expected size is 1");
            ThrowOnInvalidArg<T1>(args[0]);
            ThrowOnInvalidArg<T2>(args[1]);
            if (AllowInvoke(Delegate)) Delegate((T1)args[0], (T2)args[1]);
        }

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public void Invoke(T1 args0, T2 args1)
        {
            if (AllowInvoke(Delegate)) Delegate(args0, args1);
        }

        public override bool Find(object targetObj, MethodInfo method) => Same(Delegate, targetObj, method);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            Unbound.Runtime.GameDomain.BelongsTo(Delegate, oldContext);
    }

    internal partial class InvokableCall<T1, T2, T3> : BaseInvokableCall
    {
        protected UnityAction<T1, T2, T3> Delegate;

        public InvokableCall(object target, MethodInfo theFunction) : base(target, theFunction) =>
            Delegate = (UnityAction<T1, T2, T3>)System.Delegate.CreateDelegate(typeof(UnityAction<T1, T2, T3>), target, theFunction);

        public InvokableCall(UnityAction<T1, T2, T3> action) => Delegate = action;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args)
        {
            if (args.Length != 3) throw new ArgumentException("Passed argument 'args' is invalid size. Expected size is 1");
            ThrowOnInvalidArg<T1>(args[0]);
            ThrowOnInvalidArg<T2>(args[1]);
            ThrowOnInvalidArg<T3>(args[2]);
            if (AllowInvoke(Delegate)) Delegate((T1)args[0], (T2)args[1], (T3)args[2]);
        }

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public void Invoke(T1 args0, T2 args1, T3 args2)
        {
            if (AllowInvoke(Delegate)) Delegate(args0, args1, args2);
        }

        public override bool Find(object targetObj, MethodInfo method) => Same(Delegate, targetObj, method);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            Unbound.Runtime.GameDomain.BelongsTo(Delegate, oldContext);
    }

    internal partial class InvokableCall<T1, T2, T3, T4> : BaseInvokableCall
    {
        protected UnityAction<T1, T2, T3, T4> Delegate;

        public InvokableCall(object target, MethodInfo theFunction) : base(target, theFunction) =>
            Delegate = (UnityAction<T1, T2, T3, T4>)System.Delegate.CreateDelegate(typeof(UnityAction<T1, T2, T3, T4>), target, theFunction);

        public InvokableCall(UnityAction<T1, T2, T3, T4> action) => Delegate = action;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args)
        {
            if (args.Length != 4) throw new ArgumentException("Passed argument 'args' is invalid size. Expected size is 1");
            ThrowOnInvalidArg<T1>(args[0]);
            ThrowOnInvalidArg<T2>(args[1]);
            ThrowOnInvalidArg<T3>(args[2]);
            ThrowOnInvalidArg<T4>(args[3]);
            if (AllowInvoke(Delegate)) Delegate((T1)args[0], (T2)args[1], (T3)args[2], (T4)args[3]);
        }

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public void Invoke(T1 args0, T2 args1, T3 args2, T4 args3)
        {
            if (AllowInvoke(Delegate)) Delegate(args0, args1, args2, args3);
        }

        public override bool Find(object targetObj, MethodInfo method) => Same(Delegate, targetObj, method);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            Unbound.Runtime.GameDomain.BelongsTo(Delegate, oldContext);
    }

    /// <summary>A persistent call with a fixed argument (the Int, Float, String, Bool and Object modes):
    /// whatever the event passes, its method gets that argument.</summary>
    internal partial class CachedInvokableCall<T> : InvokableCall<T>
    {
        readonly T m_Arg1;

        public CachedInvokableCall(Object target, MethodInfo theFunction, T argument) : base(target, theFunction) => m_Arg1 = argument;

        internal override bool IgnoresArgs => true;

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(object[] args) => base.Invoke(m_Arg1);

        [Unbound.UnityFrame("Invoke", Inlined = true), MethodImpl(MethodImplOptions.NoInlining)]
        public override void Invoke(T arg0) => base.Invoke(m_Arg1);

        internal override bool BelongsTo(System.Runtime.Loader.AssemblyLoadContext oldContext) =>
            base.BelongsTo(oldContext)
            || (m_Arg1 != null && Unbound.Runtime.GameDomain.BelongsTo(m_Arg1.GetType(), oldContext));
    }

    /// <summary>The calls of one event: its persistent calls, then its runtime listeners. An Invoke
    /// goes over the executing list. An added call makes it again, in place, at the next Invoke: an
    /// Invoke of the same event from a listener then changes the rest of the outer one too; a
    /// removal replaces it at once, leaving the outer Invoke its list (matches the Unity 6000.0.71f1
    /// Editor, tests/projects/eventstacks changes.*).</summary>
    internal partial class InvokableCallList
    {
        static readonly List<BaseInvokableCall> s_EmptyCalls = new List<BaseInvokableCall>(0);

        List<BaseInvokableCall> m_PersistentCalls;
        List<BaseInvokableCall> m_RuntimeCalls;
        List<BaseInvokableCall> m_ExecutingCalls = s_EmptyCalls;
        int m_ActiveInvokes;
        bool m_NeedsUpdate;

        public InvokableCallList() { }

        public int Count => (m_PersistentCalls?.Count ?? 0) + (m_RuntimeCalls?.Count ?? 0);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void EnterInvoke() => m_ActiveInvokes++;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void ExitInvoke() => m_ActiveInvokes--;

        public void AddPersistentInvokableCall(BaseInvokableCall call)
        {
            (m_PersistentCalls ??= new List<BaseInvokableCall>(2)).Add(call);
            m_NeedsUpdate = true;
        }

        public void AddListener(BaseInvokableCall call)
        {
            (m_RuntimeCalls ??= new List<BaseInvokableCall>(2)).Add(call);
            m_NeedsUpdate = true;
        }

        public void RemoveListener(object targetObj, MethodInfo method)
        {
            var runtime = m_RuntimeCalls;
            if (runtime != null && runtime.Count > 0)
            {
                int count = runtime.Count;
                if (count <= 64)
                {
                    // Evaluate every Find() before mutating so a null-delegate listener throws
                    // identically without partially removing earlier matches.
                    ulong removeMask = 0;
                    for (int i = 0; i < count; i++)
                        if (runtime[i].Find(targetObj, method))
                            removeMask |= 1UL << i;
                    if (removeMask != 0)
                    {
                        int write = 0;
                        for (int i = 0; i < count; i++)
                        {
                            if ((removeMask & (1UL << i)) == 0)
                            {
                                if (write != i) runtime[write] = runtime[i];
                                write++;
                            }
                        }
                        runtime.RemoveRange(write, count - write);
                    }
                }
                else
                {
                    var flags = ArrayPool<bool>.Shared.Rent(count);
                    try
                    {
                        bool any = false;
                        for (int i = 0; i < count; i++)
                        {
                            bool match = runtime[i].Find(targetObj, method);
                            flags[i] = match;
                            any |= match;
                        }
                        if (any)
                        {
                            int write = 0;
                            for (int i = 0; i < count; i++)
                            {
                                if (!flags[i])
                                {
                                    if (write != i) runtime[write] = runtime[i];
                                    write++;
                                }
                            }
                            runtime.RemoveRange(write, count - write);
                        }
                    }
                    finally
                    {
                        ArrayPool<bool>.Shared.Return(flags);
                    }
                }
            }
            Replace();
        }

        public void Clear()
        {
            if (m_RuntimeCalls != null && m_RuntimeCalls.Count > 0)
                m_RuntimeCalls.Clear();
            Replace();
        }

        public void ClearPersistent()
        {
            if (m_PersistentCalls == null || m_PersistentCalls.Count == 0)
            {
                if (m_ActiveInvokes == 0) return;
                Replace();
                return;
            }
            m_PersistentCalls.Clear();
            Replace();
        }

        internal int RemoveDomainListeners(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            bool changed = false;
            int runtimeRemoved = 0;
            if (oldContext == null)
            {
                int persistentCount = m_PersistentCalls?.Count ?? 0;
                int runtimeCount = m_RuntimeCalls?.Count ?? 0;
                changed = persistentCount > 0 || runtimeCount > 0;
                runtimeRemoved = runtimeCount;
                if (changed)
                {
                    m_PersistentCalls?.Clear();
                    m_RuntimeCalls?.Clear();
                    Replace();
                }
                return runtimeRemoved;
            }
            if (m_PersistentCalls != null)
            {
                for (int i = m_PersistentCalls.Count - 1; i >= 0; i--)
                {
                    if (m_PersistentCalls[i].BelongsTo(oldContext))
                    {
                        m_PersistentCalls.RemoveAt(i);
                        changed = true;
                    }
                }
            }
            if (m_RuntimeCalls != null)
            {
                for (int i = m_RuntimeCalls.Count - 1; i >= 0; i--)
                {
                    if (m_RuntimeCalls[i].BelongsTo(oldContext))
                    {
                        m_RuntimeCalls.RemoveAt(i);
                        runtimeRemoved++;
                        changed = true;
                    }
                }
            }
            if (changed) Replace();
            return runtimeRemoved;
        }

        /// <summary>A removal makes the executing list anew at once while an Invoke is under way so
        /// the outer Invoke goes on over the list it took (tests/projects/eventstacks
        /// changes.nested_invoke_after_remove*, nested_invoke_after_persistent_off). Outside an
        /// active Invoke, no caller holds <see cref="m_ExecutingCalls"/> so it is updated lazily in
        /// place on the next <see cref="PrepareInvoke"/> with zero allocation.</summary>
        void Replace()
        {
            int total = Count;
            if (m_ActiveInvokes == 0)
            {
                if (total == 0)
                {
                    if (!ReferenceEquals(m_ExecutingCalls, s_EmptyCalls))
                        m_ExecutingCalls.Clear();
                    m_NeedsUpdate = false;
                }
                else
                {
                    m_NeedsUpdate = true;
                }
                return;
            }
            if (total == 0)
            {
                m_ExecutingCalls = s_EmptyCalls;
                m_NeedsUpdate = false;
                return;
            }
            var executing = new List<BaseInvokableCall>(total);
            if (m_PersistentCalls != null && m_PersistentCalls.Count > 0)
                executing.AddRange(m_PersistentCalls);
            if (m_RuntimeCalls != null && m_RuntimeCalls.Count > 0)
                executing.AddRange(m_RuntimeCalls);
            m_ExecutingCalls = executing;
            m_NeedsUpdate = false;
        }

        public List<BaseInvokableCall> PrepareInvoke()
        {
            if (m_NeedsUpdate)
            {
                int total = Count;
                if (total == 0)
                {
                    if (!ReferenceEquals(m_ExecutingCalls, s_EmptyCalls))
                        m_ExecutingCalls.Clear();
                }
                else
                {
                    if (ReferenceEquals(m_ExecutingCalls, s_EmptyCalls))
                        m_ExecutingCalls = new List<BaseInvokableCall>(total);
                    else
                        m_ExecutingCalls.Clear();
                    if (m_PersistentCalls != null && m_PersistentCalls.Count > 0)
                        m_ExecutingCalls.AddRange(m_PersistentCalls);
                    if (m_RuntimeCalls != null && m_RuntimeCalls.Count > 0)
                        m_ExecutingCalls.AddRange(m_RuntimeCalls);
                }
                m_NeedsUpdate = false;
            }
            return m_ExecutingCalls;
        }
    }
}
