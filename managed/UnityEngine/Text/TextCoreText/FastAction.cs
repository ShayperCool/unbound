using System;
using System.Collections.Generic;
using System.Runtime.Loader;
using Unbound.Runtime;

namespace UnityEngine.TextCore.Text
{
    /// <summary>
    /// Delegate container with O(1) add/remove and duplicate suppression
    /// (Scripting API 6000.0 <c>FastAction</c>; measured on Unity 6000.0.71f1 in
    /// <c>tests/projects/textcoreevents</c> <c>fastaction.*</c>, including self-removal during
    /// <c>Call()</c> terminating the active traversal on the detached node).
    /// </summary>
    public partial class FastAction
    {
        readonly LinkedList<Action> m_Delegates = new LinkedList<Action>();
        readonly Dictionary<Action, LinkedListNode<Action>> m_Lookup = new Dictionary<Action, LinkedListNode<Action>>();

        public FastAction() { }

        public void Add(Action rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction.Add"); return; }
            if (m_Lookup.ContainsKey(rhs)) return;
            m_Lookup[rhs] = m_Delegates.AddLast(rhs);
        }

        public void Remove(Action rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction.Remove"); return; }
            if (m_Lookup.TryGetValue(rhs, out var node))
            {
                m_Lookup.Remove(rhs);
                m_Delegates.Remove(node);
            }
        }

        public void Call()
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction.Call"); return; }
            var node = m_Delegates.First;
            while (node != null)
            {
                node.Value();
                node = node.Next;
            }
        }

        internal void RemoveDomainDelegates(AssemblyLoadContext oldContext)
        {
            var node = m_Delegates.First;
            while (node != null)
            {
                var next = node.Next;
                if (GameDomain.BelongsTo(node.Value, oldContext))
                {
                    m_Lookup.Remove(node.Value);
                    m_Delegates.Remove(node);
                }
                node = next;
            }
        }
    }

    public partial class FastAction<A>
    {
        readonly LinkedList<Action<A>> m_Delegates = new LinkedList<Action<A>>();
        readonly Dictionary<Action<A>, LinkedListNode<Action<A>>> m_Lookup = new Dictionary<Action<A>, LinkedListNode<Action<A>>>();

        public FastAction() { }

        public void Add(Action<A> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A>.Add"); return; }
            if (m_Lookup.ContainsKey(rhs)) return;
            m_Lookup[rhs] = m_Delegates.AddLast(rhs);
        }

        public void Remove(Action<A> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A>.Remove"); return; }
            if (m_Lookup.TryGetValue(rhs, out var node))
            {
                m_Lookup.Remove(rhs);
                m_Delegates.Remove(node);
            }
        }

        public void Call(A a)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A>.Call"); return; }
            var node = m_Delegates.First;
            while (node != null)
            {
                node.Value(a);
                node = node.Next;
            }
        }

        internal void RemoveDomainDelegates(AssemblyLoadContext oldContext)
        {
            var node = m_Delegates.First;
            while (node != null)
            {
                var next = node.Next;
                if (GameDomain.BelongsTo(node.Value, oldContext))
                {
                    m_Lookup.Remove(node.Value);
                    m_Delegates.Remove(node);
                }
                node = next;
            }
        }
    }

    public partial class FastAction<A, B>
    {
        readonly LinkedList<Action<A, B>> m_Delegates = new LinkedList<Action<A, B>>();
        readonly Dictionary<Action<A, B>, LinkedListNode<Action<A, B>>> m_Lookup = new Dictionary<Action<A, B>, LinkedListNode<Action<A, B>>>();

        public FastAction() { }

        public void Add(Action<A, B> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B>.Add"); return; }
            if (m_Lookup.ContainsKey(rhs)) return;
            m_Lookup[rhs] = m_Delegates.AddLast(rhs);
        }

        public void Remove(Action<A, B> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B>.Remove"); return; }
            if (m_Lookup.TryGetValue(rhs, out var node))
            {
                m_Lookup.Remove(rhs);
                m_Delegates.Remove(node);
            }
        }

        public void Call(A a, B b)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B>.Call"); return; }
            var node = m_Delegates.First;
            while (node != null)
            {
                node.Value(a, b);
                node = node.Next;
            }
        }

        internal void RemoveDomainDelegates(AssemblyLoadContext oldContext)
        {
            var node = m_Delegates.First;
            while (node != null)
            {
                var next = node.Next;
                if (GameDomain.BelongsTo(node.Value, oldContext))
                {
                    m_Lookup.Remove(node.Value);
                    m_Delegates.Remove(node);
                }
                node = next;
            }
        }
    }

    public partial class FastAction<A, B, C>
    {
        readonly LinkedList<Action<A, B, C>> m_Delegates = new LinkedList<Action<A, B, C>>();
        readonly Dictionary<Action<A, B, C>, LinkedListNode<Action<A, B, C>>> m_Lookup = new Dictionary<Action<A, B, C>, LinkedListNode<Action<A, B, C>>>();

        public FastAction() { }

        public void Add(Action<A, B, C> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B, C>.Add"); return; }
            if (m_Lookup.ContainsKey(rhs)) return;
            m_Lookup[rhs] = m_Delegates.AddLast(rhs);
        }

        public void Remove(Action<A, B, C> rhs)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B, C>.Remove"); return; }
            if (m_Lookup.TryGetValue(rhs, out var node))
            {
                m_Lookup.Remove(rhs);
                m_Delegates.Remove(node);
            }
        }

        public void Call(A a, B b, C c)
        {
            if (!Compat.TextCoreAndAnimationEventsMeasured) { Stubs.NotImplemented("UnityEngine.TextCore.Text.FastAction<A, B, C>.Call"); return; }
            var node = m_Delegates.First;
            while (node != null)
            {
                node.Value(a, b, c);
                node = node.Next;
            }
        }

        internal void RemoveDomainDelegates(AssemblyLoadContext oldContext)
        {
            var node = m_Delegates.First;
            while (node != null)
            {
                var next = node.Next;
                if (GameDomain.BelongsTo(node.Value, oldContext))
                {
                    m_Lookup.Remove(node.Value);
                    m_Delegates.Remove(node);
                }
                node = next;
            }
        }
    }
}
