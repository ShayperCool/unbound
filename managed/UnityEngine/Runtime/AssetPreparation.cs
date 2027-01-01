using System;
using System.Threading;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>Bounded speculative payloads (up to <see cref="MaxConcurrent"/> active across both
    /// preloading queues). Retain each slot through integration so a held activation cannot
    /// accumulate unbounded decoded files. A synchronous getter can bypass the slots for one
    /// request while its caller waits. Only the worker touches the payload until it publishes
    /// readiness. Never inline a task on the waiter.</summary>
    internal abstract class AssetPreparation : IThreadPoolWorkItem
    {
        internal const int MaxConcurrent = 2;
        static readonly object s_SlotLock = new();
        static readonly AssetPreparation[] s_Active = new AssetPreparation[MaxConcurrent];
        static int s_ActiveCount;
        static int s_QueueActiveCount;
        internal static int ActiveCount => Volatile.Read(ref s_ActiveCount);
        /// <summary>True when a queue-owned preparation is holding the loader head (preserving
        /// <c>SceneOperationQueue</c>'s single-head priority sorting contract) or when all
        /// <see cref="MaxConcurrent"/> worker slots are occupied.</summary>
        internal static bool Busy => Volatile.Read(ref s_QueueActiveCount) > 0
            || Volatile.Read(ref s_ActiveCount) >= MaxConcurrent;
        internal bool IsReady => m_Ready;
        bool m_Started, m_Integrating, m_Speculative;
        int m_HasSlot;
        volatile bool m_Ready, m_Cancelled;
        Exception m_Error;

        // Snapshot keys on the main thread, after the loader has selected by priority.
        protected abstract bool NeedsWorker();
        protected abstract void Prepare();
        protected abstract bool Integrate(AsyncOperationState state);
        protected virtual void Detach() { }
        protected virtual void Release() { }
        /// <summary>Two preparations with equal non-null conflict keys serialize so duplicate or
        /// same-bundle speculative loads do not decode the same assets concurrently before the
        /// first one integrates. Distinct keys (such as different AssetBundles) prepare in
        /// parallel up to <see cref="MaxConcurrent"/>.</summary>
        protected virtual object ConflictKey => GetType();
        protected bool Cancelled => m_Cancelled;

        bool TryAcquireSlot(bool speculative)
        {
            var key = ConflictKey;
            lock (s_SlotLock)
            {
                int free = -1;
                bool hasNonSpeculativePeer = false;
                for (int i = 0; i < MaxConcurrent; i++)
                {
                    var active = s_Active[i];
                    if (active == null)
                    {
                        if (free < 0) free = i;
                        continue;
                    }
                    if (ReferenceEquals(active, this))
                    {
                        if (!speculative && m_Speculative)
                        {
                            m_Speculative = false;
                            Volatile.Write(ref s_QueueActiveCount, s_QueueActiveCount + 1);
                        }
                        Volatile.Write(ref m_HasSlot, 1);
                        return true;
                    }
                    if (speculative)
                    {
                        if (key != null && Equals(active.ConflictKey, key))
                            return false;
                        if (!active.m_Speculative && active.GetType() == GetType())
                            hasNonSpeculativePeer = true;
                    }
                    else
                    {
                        // Never let a speculative prefetch block a queue-committed preparation
                        // (e.g. if priority sorting moves a higher-priority request for the same
                        // bundle ahead of a speculative entry). Serialize only against other
                        // non-speculative entries with the same ConflictKey.
                        if (!active.m_Speculative && key != null && Equals(active.ConflictKey, key))
                            return false;
                    }
                }
                if (free < 0) return false;
                if (speculative && !hasNonSpeculativePeer) return false;
                m_Speculative = speculative;
                s_Active[free] = this;
                Volatile.Write(ref m_HasSlot, 1);
                Volatile.Write(ref s_ActiveCount, s_ActiveCount + 1);
                if (!speculative)
                    Volatile.Write(ref s_QueueActiveCount, s_QueueActiveCount + 1);
                return true;
            }
        }

        /// <summary>Opportunistically claims a spare worker slot while a non-speculative peer
        /// of the same type is already active. Because speculative slots never set
        /// <see cref="s_QueueActiveCount"/> and never block non-speculative acquisitions, queued
        /// priority-ordered requests remain sortable and can never deadlock.</summary>
        internal void TryPreStart()
        {
            if (m_Started || Cancelled
                || Volatile.Read(ref s_QueueActiveCount) == 0
                || Volatile.Read(ref s_ActiveCount) >= MaxConcurrent)
                return;
            if (!TryAcquireSlot(speculative: true)) return;
            StartWork(speculative: true);
        }

        internal bool Poll(bool force = false)
        {
            if (m_Started)
            {
                if (Volatile.Read(ref m_HasSlot) != 0 && m_Speculative)
                {
                    lock (s_SlotLock)
                    {
                        if (m_HasSlot != 0 && m_Speculative)
                        {
                            m_Speculative = false;
                            Volatile.Write(ref s_QueueActiveCount, s_QueueActiveCount + 1);
                        }
                    }
                }
                return m_Ready;
            }
            if (Volatile.Read(ref m_HasSlot) == 0 && !TryAcquireSlot(speculative: false) && !force) return false;
            return StartWork(speculative: false);
        }

        bool StartWork(bool speculative)
        {
            m_Started = true;
            try
            {
                if (NeedsWorker() && !Cancelled)
                {
                    if (ThreadPool.UnsafeQueueUserWorkItem(this, preferLocal: false)) return false;
                    throw new InvalidOperationException("Could not schedule asset preparation.");
                }
            }
            catch (Exception ex) { m_Error = ex; }
            m_Ready = true;
            // A lookup hook may have reset Play before there was a worker to release us.
            // A warm/missing speculative pre-start needs no worker and must immediately free its
            // spare slot so cold bundles can prepare concurrently.
            if (Cancelled || speculative) ReleaseSlot();
            return true;
        }

        void IThreadPoolWorkItem.Execute()
        {
            try { if (!Cancelled) Prepare(); }
            catch (Exception ex) { m_Error = ex; }
            lock (this)
            {
                m_Ready = true;
                if (Cancelled) ReleaseSlot();
                Monitor.PulseAll(this);
            }
        }

        void ReleaseSlot()
        {
            if (Volatile.Read(ref m_HasSlot) != 0)
            {
                lock (s_SlotLock)
                {
                    if (m_HasSlot != 0)
                    {
                        Volatile.Write(ref m_HasSlot, 0);
                        bool wasSpeculative = m_Speculative;
                        m_Speculative = false;
                        for (int i = 0; i < MaxConcurrent; i++)
                        {
                            if (ReferenceEquals(s_Active[i], this))
                            {
                                s_Active[i] = null;
                                Volatile.Write(ref s_ActiveCount, s_ActiveCount - 1);
                                if (!wasSpeculative)
                                    Volatile.Write(ref s_QueueActiveCount, s_QueueActiveCount - 1);
                                break;
                            }
                        }
                    }
                }
            }
            Release();
        }

        internal void Discard()
        {
            Detach();
            lock (this)
            {
                m_Cancelled = true;
                if (!m_Started || m_Ready) ReleaseSlot();
            }
        }

        internal bool Finish(AsyncOperationState state, bool force = true)
        {
            MainThreadCheck.Check("get_asset");
            if (m_Integrating) return false;
            m_Integrating = true;
            bool finished = true;
            try
            {
                do
                {
                    if (!Poll(force))
                    {
                        if (!force) return finished = false;
                        lock (this)
                            while (!m_Ready) Monitor.Wait(this);
                    }
                    if (Cancelled) break;
                    if (m_Error != null) { Debug.LogException(m_Error); break; }
                    if (state.Generation?.Retired == true || Integrate(state) || Cancelled) break;
                    // Large result sets hand off one bounded group per preloading pass.
                    m_Started = m_Ready = false;
                    if (!force)
                    {
                        Poll();
                        return finished = false;
                    }
                } while (true);
            }
            catch (Exception e) { Debug.LogException(e); }
            finally
            {
                m_Integrating = false;
                if (finished && state.Preparation == this)
                {
                    state.Preparation = null;
                    Detach();
                    ReleaseSlot();
                }
            }
            return true;
        }
    }
}
