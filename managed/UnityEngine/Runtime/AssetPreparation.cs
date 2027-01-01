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
        internal static int ActiveCount => Volatile.Read(ref s_ActiveCount);
        internal static bool Busy => Volatile.Read(ref s_ActiveCount) >= MaxConcurrent;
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
                        if (!speculative) m_Speculative = false;
                        Volatile.Write(ref m_HasSlot, 1);
                        return true;
                    }
                    if (key != null && Equals(active.ConflictKey, key))
                        return false;
                    if (!active.m_Speculative && active.GetType() == GetType())
                        hasNonSpeculativePeer = true;
                }
                if (free < 0) return false;
                if (speculative && !hasNonSpeculativePeer) return false;
                m_Speculative = speculative;
                s_Active[free] = this;
                Volatile.Write(ref m_HasSlot, 1);
                Volatile.Write(ref s_ActiveCount, s_ActiveCount + 1);
                return true;
            }
        }

        /// <summary>Opportunistically claims a spare worker slot while a non-speculative peer
        /// of the same type is already active. Keeping at least one slot owned by a non-speculative
        /// loader entry guarantees <see cref="Busy"/> drops to false once the loader drains it,
        /// so queued priority-ordered requests can never deadlock waiting for a slot.</summary>
        internal void TryPreStart()
        {
            if (m_Started || Cancelled || ActiveCount == 0 || Busy) return;
            if (!TryAcquireSlot(speculative: true)) return;
            StartWork();
        }

        internal bool Poll(bool force = false)
        {
            if (m_Started)
            {
                if (m_Speculative && Volatile.Read(ref m_HasSlot) != 0)
                    lock (s_SlotLock) m_Speculative = false;
                return m_Ready;
            }
            if (Volatile.Read(ref m_HasSlot) == 0 && !TryAcquireSlot(speculative: false) && !force) return false;
            return StartWork();
        }

        bool StartWork()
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
            // Even a warm batch can have a cold continuation or be invalidated before
            // integration. A later worker must never own the slot needed by the head.
            if (Cancelled) ReleaseSlot();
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
            if (Interlocked.Exchange(ref m_HasSlot, 0) == 1)
            {
                lock (s_SlotLock)
                {
                    m_Speculative = false;
                    for (int i = 0; i < MaxConcurrent; i++)
                    {
                        if (ReferenceEquals(s_Active[i], this))
                        {
                            s_Active[i] = null;
                            Volatile.Write(ref s_ActiveCount, s_ActiveCount - 1);
                            break;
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
