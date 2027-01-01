using System;
using System.Threading;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>One speculative payload across both preloading queues. Retain the slot
    /// through integration so a held activation cannot accumulate decoded files. A synchronous
    /// getter can bypass the slot for one request while its caller waits. Only the worker
    /// touches the payload until it publishes readiness. Never inline a task on the waiter.</summary>
    internal abstract class AssetPreparation : IThreadPoolWorkItem
    {
        static AssetPreparation s_Active;
        internal static bool Busy => Volatile.Read(ref s_Active) != null;
        bool m_Started, m_Integrating;
        volatile bool m_Ready, m_Cancelled;
        Exception m_Error;

        // Snapshot keys on the main thread, after the loader has selected by priority.
        protected abstract bool NeedsWorker();
        protected abstract void Prepare();
        protected abstract bool Integrate(AsyncOperationState state);
        protected virtual void Detach() { }
        protected virtual void Release() { }
        protected bool Cancelled => m_Cancelled;

        internal bool Poll(bool force = false)
        {
            if (m_Started) return m_Ready;
            var active = Interlocked.CompareExchange(ref s_Active, this, null);
            if (active != null && active != this && !force) return false;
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
            Interlocked.CompareExchange(ref s_Active, null, this);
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
