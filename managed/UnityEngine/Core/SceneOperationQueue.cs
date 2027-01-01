using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading.Tasks;
using Unbound.Runtime;

namespace UnityEngine.SceneManagement
{
    /// <summary>
    /// Scene loads, scene unloads, unused-asset unloads and Resources/AssetBundle asynchronous
    /// loads share one queue, as the background
    /// loader and the main-thread integration of Unity 6000.0 do (Scripting API:
    /// Application.backgroundLoadingPriority, AsyncOperation.priority, allowSceneActivation;
    /// measured: tests/projects/editorcallbacks --queue-budget):
    /// <list type="bullet">
    /// <item>The loader prepares requests one after another, in the order it takes them: a request
    /// made while it is idle is taken at once; the others, at its next pass, highest
    /// <see cref="AsyncOperation.priority"/> first (request order among equals). A request it has
    /// taken keeps its place whatever its priority becomes. An unused-asset unload stops the
    /// loader until it has been integrated.</item>
    /// <item>The preloading pass integrates prepared requests in that order. A scene load waits one
    /// pass after it first reaches the head prepared (its progress stays at 0.9), then integrates
    /// in a later frame once allowSceneActivation allows it; unloads integrate as soon as they
    /// head the queue. The
    /// pass goes on to the next request while its rounded elapsed time is below the
    /// backgroundLoadingPriority limit, measured on the main thread's clock like Unity's.</item>
    /// <item>LoadScene requests drain their prefix in the next frame, outside the time limit.</item>
    /// </list>
    /// Other releases retain the previous one-pass timing (<see cref="Compat.SceneAsyncPreparationMeasured"/>).
    /// </summary>
    internal sealed class SceneOperationQueue
    {
        // AsyncOperation.allowSceneActivation documents this pending progress plateau.
        const float ReadyProgress = .9f;
        // Brief synchronous wait so tiny scenes still reach ReadyProgress on the first loader pass
        // without blocking heavy game scenes on the main thread.
        const int BackgroundQuickWaitMs = 4;
        const float BackgroundProgressCap = .85f;

        /// <summary>Asset: a Resources or AssetBundle asynchronous load, which integrates at once
        /// when it reaches the head.</summary>
        internal enum Kind { Load, Unload, UnloadUnused, Asset }

        sealed class Request
        {
            internal AsyncOperation Operation;
            internal SceneData Scene;
            internal Action Work, PrepareWork, Cleanup;
            internal Func<Task> StartBackgroundPrepare;
            internal Func<double, Func<double>, float?> StepPreload;
            internal Task BackgroundTask;
            internal int Frame, ForcedFrame, ArmedFrame;
            internal long Sequence;
            internal Kind Kind;
            internal bool Started, Prepared, Armed, Forced;
            internal bool Load => Kind == Kind.Load;
            // The loader does not take further requests before this one has been integrated.
            internal bool BlocksLoader => Kind == Kind.UnloadUnused;
        }

        // Prepared prefix, optionally one active request, then the eligible priority range.
        // Slide the head instead of shifting the whole queue on each integration.
        List<Request> m_Requests = new();
        int m_Head, m_NextPrepare, m_SortedEnd;
        long m_Sequence, m_SortedRevision;
        // Milliseconds on a monotonic clock: the main thread's own by default; tests drive it.
        readonly Func<double> m_Clock;
        AsyncOperationGeneration m_Generation = new();
        Request m_Current;
        bool m_Processing, m_Preparing;

        internal SceneOperationQueue(Func<double> clockMilliseconds = null) =>
            m_Clock = clockMilliseconds ?? (() => Stopwatch.GetTimestamp() * MillisecondsPerTick);

        static readonly double MillisecondsPerTick = 1000.0 / Stopwatch.Frequency;

        /// <summary>A request is queued or integrating.</summary>
        internal bool HasWork => m_Current != null || m_Head < m_Requests.Count;

        internal bool IsUnloading
        {
            get
            {
                if (m_Current != null && m_Current.Kind == Kind.Unload && m_Current.Scene.IsLoaded) return true;
                for (int i = m_Head; i < m_Requests.Count; i++)
                    if (m_Requests[i].Kind == Kind.Unload && m_Requests[i].Scene.IsLoaded) return true;
                return false;
            }
        }

        internal void Enqueue(AsyncOperation operation, SceneData scene, Action work, Kind kind, bool async, int frame,
            Action prepare = null, Func<Task> startBackgroundPrepare = null, Func<double, Func<double>, float?> stepPreload = null, Action cleanup = null)
        {
            bool load = kind == Kind.Load;
            // An asset load's request comes bound with its own completion progress.
            if (!operation.HasOperation)
                AsyncOperation.Bind(operation, AsyncOperation.OperationCapabilities.Priority
                    | (load ? AsyncOperation.OperationCapabilities.SceneActivation : AsyncOperation.OperationCapabilities.None));
            operation.RequireState().Generation = m_Generation;
            bool forced = load && !async;
            // The LoadScene API forces earlier asynchronous work, including held activations,
            // to complete at its next-frame load. Keep allowSceneActivation's public value.
            if (forced)
                for (int i = m_Head; i < m_Requests.Count; i++)
                {
                    var pending = m_Requests[i];
                    if (pending.Forced) continue;
                    pending.Forced = true;
                    pending.ForcedFrame = frame + 1;
                }
            bool started = LoaderIdle() && (kind != Kind.Asset || !AssetPreparation.Busy);
            m_Requests.Add(new Request { Operation = operation, Scene = scene, Work = work, Kind = kind,
                Sequence = m_Sequence++, Frame = frame, Forced = forced, ForcedFrame = frame + 1, PrepareWork = prepare,
                StartBackgroundPrepare = load ? startBackgroundPrepare : null,
                StepPreload = load && !forced ? stepPreload : null,
                Cleanup = cleanup, Started = started });
            if (started && kind == Kind.Asset) operation.RequireState().Preparation?.Poll();
        }

        /// <summary>A request behind a LoadScene request is forced with it, except mobile standalone
        /// unused-asset unloads when managed memory is below budget: those remain queued for the
        /// next frame (matching LoadSceneAsync's next-frame unload timing) so the newly loaded scene
        /// reaches Start/Update and its first rendered frame without a same-frame unload hitch.</summary>
        internal void EnqueueAfterLast(AsyncOperation operation, Action work, Kind kind, int frame)
        {
            var last = m_Requests.Count > m_Head ? m_Requests[^1] : null;
            var generation = m_Generation;
            Enqueue(operation, null, work, kind, async: true, frame);
            if (!generation.Retired && last != null && last.Forced)
            {
                var added = m_Requests[m_Requests.Count - 1];
                bool deferMobileUnload = kind == Kind.UnloadUnused
                    && (ProjectInfo.IsAndroidPlayer || ProjectInfo.IsIosPlayer)
                    && !Resources.IsMobileUnloadUnderMemoryPressure();
                if (!deferMobileUnload)
                {
                    added.Forced = true;
                    added.ForcedFrame = last.ForcedFrame;
                }
                else
                {
                    // Pin position behind the forced LoadScene so same-frame higher-priority
                    // async requests cannot leapfrog this BlocksLoader barrier via SortEligible.
                    added.Started = true;
                }
            }
        }

        bool LoaderIdle() => m_NextPrepare == m_Requests.Count
            && (m_Head == m_NextPrepare || !m_Requests[^1].BlocksLoader);

        /// <summary>Take eligible work before this frame in priority order, preserving
        /// already started work and the forced LoadScene prefix. A blocked asset worker
        /// leaves subsequent requests eligible for reprioritization.</summary>
        internal void Prepare(int frame)
        {
            if (!Compat.SceneAsyncPreparationMeasured || m_Preparing) return;
            m_Preparing = true;
            var generation = m_Generation;
            int end = m_Requests.Count;
            try
            {
                if (m_NextPrepare > m_Head && m_Requests[m_NextPrepare - 1].BlocksLoader) return;
                while (m_NextPrepare < end && !generation.Retired)
                {
                    var request = m_Requests[m_NextPrepare];
                    if (frame <= request.Frame) return;
                    if (!request.Started)
                    {
                        if (!request.Forced)
                        {
                            SortEligible(frame, end);
                            request = m_Requests[m_NextPrepare];
                            if (request.Kind == Kind.Asset && request.Operation.RequireState().Preparation != null
                                && AssetPreparation.Busy) return;
                        }
                        request.Started = true;
                    }
                    // An unused-asset unload waits for all earlier integrations.
                    if (request.BlocksLoader && m_NextPrepare != m_Head) return;
                    if (!TryPrepare(request) || generation.Retired) return;
                    m_NextPrepare++;
                    if (request.BlocksLoader) return;
                }
            }
            finally { m_Preparing = false; }
        }

        // New arrivals append in frame order. Reuse the sorted suffix across passes
        // while a worker is busy. Sequence breaks ties even after a priority change.
        void SortEligible(int frame, int end)
        {
            if (m_NextPrepare < m_SortedEnd && m_SortedRevision == m_Generation.PriorityRevision
                && (m_SortedEnd == end || m_Requests[m_SortedEnd].Frame >= frame)) return;
            int stop = m_NextPrepare + 1;
            while (stop < end && !m_Requests[stop].Forced && m_Requests[stop].Frame < frame) stop++;
            if (stop > m_NextPrepare + 1)
                m_Requests.Sort(m_NextPrepare, stop - m_NextPrepare, PriorityOrder.Instance);
            m_SortedEnd = stop;
            m_SortedRevision = m_Generation.PriorityRevision;
        }

        sealed class PriorityOrder : IComparer<Request>
        {
            internal static readonly PriorityOrder Instance = new();
            public int Compare(Request left, Request right)
            {
                int order = right.Operation.priority.CompareTo(left.Operation.priority);
                return order != 0 ? order : left.Sequence.CompareTo(right.Sequence);
            }
        }

        bool TryPrepare(Request request)
        {
            if (request.Kind == Kind.Asset && !request.Forced
                && request.Operation.RequireState().Preparation is { } work && !work.Poll()) return false;
            if (!request.Load || (request.StartBackgroundPrepare == null && request.StepPreload == null))
            {
                Prepare(request);
                return true;
            }
            if (request.Forced)
            {
                request.StepPreload = null;
                WaitBackgroundTask(request);
                Prepare(request);
                return true;
            }
            if (request.StartBackgroundPrepare != null && request.BackgroundTask == null)
            {
                request.Started = true;
                try { request.BackgroundTask = request.StartBackgroundPrepare(); }
                catch (Exception e)
                {
                    Debug.LogException(e);
                    request.StartBackgroundPrepare = null;
                }
                if (request.BackgroundTask != null && !request.BackgroundTask.IsCompleted)
                    WaitIgnoringFault(request.BackgroundTask, BackgroundQuickWaitMs);
            }
            if (request.BackgroundTask != null && !request.BackgroundTask.IsCompleted)
            {
                float current = request.Operation.ProgressInternal;
                request.Operation.ProgressInternal = current < .1f
                    ? .1f
                    : Math.Min(BackgroundProgressCap, current + .05f);
                return false;
            }
            if (request.BackgroundTask != null)
            {
                WaitBackgroundTask(request);
                request.StartBackgroundPrepare = null;
            }
            if (request.StepPreload != null)
            {
                request.Started = true;
                float? pendingProgress = null;
                try
                {
                    int limit = PreloadSliceMilliseconds(Application.backgroundLoadingPriority);
                    pendingProgress = request.StepPreload(limit, m_Clock);
                }
                catch (Exception e)
                {
                    Debug.LogException(e);
                    request.StepPreload = null;
                }
                if (pendingProgress.HasValue)
                {
                    float next = Math.Min(BackgroundProgressCap, pendingProgress.Value);
                    if (next > request.Operation.ProgressInternal)
                        request.Operation.ProgressInternal = next;
                    return false;
                }
                request.StepPreload = null;
            }
            Prepare(request);
            return true;
        }

        static void WaitIgnoringFault(Task task, int milliseconds)
        {
            try { task.Wait(milliseconds); }
            catch (AggregateException) { }
        }

        static void WaitBackgroundTask(Request request)
        {
            var task = request.BackgroundTask;
            if (task == null) return;
            request.BackgroundTask = null;
            try
            {
                if (!task.IsCompleted) task.Wait();
                else if (task.IsFaulted && task.Exception != null)
                    Debug.LogException(task.Exception.GetBaseException());
            }
            catch (AggregateException e)
            {
                Debug.LogException(e.GetBaseException());
            }
            catch (Exception e)
            {
                Debug.LogException(e);
            }
        }

        static void Prepare(Request request)
        {
            request.Started = true;
            request.Prepared = true;
            if (!request.Load) return;
            try { request.PrepareWork?.Invoke(); }
            catch (Exception e) { Debug.LogException(e); }
            request.Operation.ProgressInternal = ReadyProgress;
        }

        internal void Process(int frame)
        {
            if (m_Processing || m_Preparing) return;
            m_Processing = true;
            try
            {
                if (Compat.SceneAsyncPreparationMeasured) ProcessMeasured(frame);
                else ProcessOnePass(frame);
            }
            finally { m_Processing = false; }
        }

        /// <summary>On a graceful Play exit the Editor completes queued asset requests
        /// before OnApplicationQuit (assetasync, 6000.0.71f1). Stop at a scene or other
        /// barrier. Work added by completion callbacks belongs to the subsequent reset.</summary>
        internal void CompleteAssetsOnPlayExit()
        {
            if (!Compat.SceneAsyncPreparationMeasured || m_Processing || m_Preparing) return;
            int end = m_Head;
            while (end < m_Requests.Count && m_Requests[end].Kind == Kind.Asset
                && m_Requests[end].Operation is ResourceRequest) end++;
            if (end == m_Head) return;

            var generation = m_Generation;
            int remaining = end - m_Head;
            int first = m_Head;
            while (first < end && (m_Requests[first].Started || m_Requests[first].Forced)) first++;
            if (end - first > 1) m_Requests.Sort(first, end - first, PriorityOrder.Instance);
            // A reentrant preloading pass must not move newly queued work into this prefix.
            m_Preparing = m_Processing = true;
            try
            {
                while (remaining-- > 0 && !generation.Retired)
                    Integrate(m_Requests[m_Head]);
            }
            finally { m_Preparing = m_Processing = false; }
        }

        void ProcessMeasured(int frame)
        {
            int limit = LoadingLimitMilliseconds(Application.backgroundLoadingPriority);
            double start = m_Clock();
            // Work queued inside callbacks waits for a later pass, including reentry.
            int count = m_Requests.Count - m_Head;
            var generation = m_Generation;
            while (count-- > 0 && m_Head < m_Requests.Count && generation == m_Generation)
            {
                var request = m_Requests[m_Head];
                if (request.Forced)
                {
                    if (frame < request.ForcedFrame) break;
                    Integrate(request);
                    continue;
                }
                if (request.Load)
                {
                    if (!request.Prepared) break;
                    if (!request.Armed)
                    {
                        request.Armed = true;
                        request.ArmedFrame = frame;
                        break;
                    }
                    if (frame <= request.ArmedFrame || !request.Operation.allowSceneActivation) break;
                }
                // An unused-asset unload integrates once the loader has prepared it.
                else if (request.BlocksLoader && !request.Prepared) break;
                // An off-main-thread asset load (e.g. AssetBundle.LoadFromFileAsync) waits
                // non-blockingly for its background task unless forced by a sync LoadScene.
                else if (request.Kind == Kind.Asset && (frame <= request.Frame || !request.Started
                    || !request.Operation.IsReadyToCompleteInternal)) break;
                if (generation.Retired) break;
                Integrate(request);
                // Rounded to whole milliseconds, as the limit is.
                if ((long)(m_Clock() - start + .5) >= limit) break;
                // Give a queued asset the just-released slot in this pass. Warm bursts
                // run up to the integration limit, cold work returns to the worker.
                if (request.Kind == Kind.Asset && generation == m_Generation && m_Head < m_Requests.Count
                    && !m_Requests[m_Head].Started && m_Requests[m_Head].Kind == Kind.Asset)
                    Prepare(frame);
            }
        }

        void ProcessOnePass(int frame)
        {
            int count = m_Requests.Count - m_Head;
            var generation = m_Generation;
            while (count-- > 0 && m_Head < m_Requests.Count && generation == m_Generation)
            {
                var request = m_Requests[m_Head];
                if (request.Forced && frame < request.ForcedFrame) break;
                if (!request.Forced && request.Load && !request.Operation.allowSceneActivation)
                {
                    request.Operation.ProgressInternal = ReadyProgress;
                    break;
                }
                Integrate(request);
            }
        }

        void Integrate(Request request)
        {
            var generation = m_Generation;
            m_Requests[m_Head++] = null;
            m_NextPrepare = Math.Max(m_NextPrepare, m_Head);
            if (m_Head >= m_Requests.Count - m_Head)
            {
                m_Requests.RemoveRange(0, m_Head);
                m_NextPrepare -= m_Head;
                m_SortedEnd = Math.Max(0, m_SortedEnd - m_Head);
                m_Head = 0;
            }
            m_Current = request;
            try
            {
                if (request.Load && !request.Prepared)
                {
                    WaitBackgroundTask(request);
                    Prepare(request);
                }
                if (!generation.Retired) request.Work();
            }
            catch (Exception e) { Debug.LogException(e); }
            finally
            {
                InvokeCleanup(request);
                try { request.Operation.Complete(); }
                finally { m_Current = null; }
            }
        }

        static void InvokeCleanup(Request request)
        {
            var cleanup = request.Cleanup;
            if (cleanup == null) return;
            request.Cleanup = null;
            try { cleanup(); }
            catch (Exception e) { Debug.LogException(e); }
        }

        /// <summary>The main-thread time asynchronous integration may use per frame (Scripting API
        /// 6000.0, Application.backgroundLoadingPriority: Low 2 ms, BelowNormal 4 ms, Normal 10 ms,
        /// High 50 ms); a value ThreadPriority does not name gets the BelowNormal limit.</summary>
        internal static int LoadingLimitMilliseconds(ThreadPriority priority) => priority switch
        {
            ThreadPriority.Low => 2,
            ThreadPriority.BelowNormal => 4,
            ThreadPriority.Normal => 10,
            ThreadPriority.High => 50,
            _ => 4,
        };

        /// <summary>Main-thread time slice per frame for asynchronous scene asset preloading.
        /// Unity reads and prepares scene assets continuously on its background loader thread
        /// regardless of frame rate, while <see cref="Application.backgroundLoadingPriority"/>
        /// bounds main-thread integration (<see cref="LoadingLimitMilliseconds"/>). Unbound's
        /// preload step creates managed/GPU assets on the main thread, so using the 2-4 ms
        /// integration cap would stretch large scene loads across hundreds of frames at 30-60 FPS.
        /// This keeps individual preload frames bounded while completing loads promptly across
        /// frame rates.</summary>
        internal static int PreloadSliceMilliseconds(ThreadPriority priority) => priority switch
        {
            ThreadPriority.Low => 24,
            ThreadPriority.BelowNormal => 32,
            ThreadPriority.Normal => 40,
            ThreadPriority.High => 50,
            _ => 32,
        };

        internal void Clear()
        {
            m_Generation.Retired = true;
            m_Generation = new();
            // The current integration owns its slot until it unwinds. Resource loads made
            // inside its callbacks must still wait for the next preloading pass.
            if (m_Requests.Count == 0) return;
            var requests = m_Requests;
            int head = m_Head;
            m_Requests = new();
            m_Head = m_NextPrepare = m_SortedEnd = 0;
            for (int i = head; i < requests.Count; i++)
            {
                var request = requests[i];
                InvokeCleanup(request);
                request.Operation.DiscardIfIncomplete();
            }
        }
    }
}
