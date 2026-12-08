using System;
using System.Diagnostics;

namespace UnityEngine
{
    public partial struct FrameTiming
    {
        public double cpuFrameTime;
        public double cpuMainThreadFrameTime;
        public double cpuMainThreadPresentWaitTime;
        public double cpuRenderThreadFrameTime;
        public double gpuFrameTime;
        public ulong frameStartTimestamp;
        public ulong firstSubmitTimestamp;
        public ulong cpuTimePresentCalled;
        public ulong cpuTimeFrameComplete;
        public float heightScale;
        public float widthScale;
        public uint syncInterval;
    }

    /// <summary>
    /// Frame timings as the Editor keeps them: always on ("FrameTimingManager is always active in
    /// development builds and the Unity Editor", Unity 6000.0 Manual), the last frames newest
    /// first. Matches the Unity 6000.0.71f1 Linux Editor (OpenGLCore, tests/projects/asyncread:
    /// nanosecond timers, no GPU frame time, no present wait, syncInterval = refresh rate) and the
    /// Unity 6000.0.71f1 macOS Editor (Metal, tests/projects/macframetiming and
    /// tests/projects/asyncread metal.jsonl: hardware Metal GPU frame time, CPU timer frequency
    /// 999999999, GPU timer frequency 1000000000, GetVSyncsPerSecond returning the rounded refresh
    /// rate, syncInterval = 1, cpuTimeFrameComplete = cpuTimePresentCalled, scales following
    /// ScalableBufferManager).
    /// </summary>
    public static partial class FrameTimingManager
    {
        [Unbound.EditorFaithful("always active in the Editor (Unity 6000.0 Manual; asyncread timing.enabled)")]
        public static bool IsFeatureEnabled() => true;

        /// <summary>The Editor captures every frame itself; an explicit capture changes nothing
        /// (asyncread timing.countsPerFrame: the counts before and after it agree).</summary>
        [Unbound.EditorFaithful("the Editor captures every frame itself (asyncread timing.captureNoEffect)")]
        public static void CaptureFrameTimings()
        {
        }

        /// <summary>The newest <paramref name="numFrames"/> frames (at most the frames kept),
        /// written newest first into <paramref name="timings"/> as far as it reaches. The count
        /// returned does not depend on the array: the Editor returns it for a shorter array too
        /// (and writes past such an array's end, which Unbound does not).</summary>
        public static uint GetLatestTimings(uint numFrames, FrameTiming[] timings) =>
            Unbound.Runtime.FrameTimings.Engine.Latest(numFrames, timings);

        public static float GetVSyncsPerSecond()
        {
            double rate = Screen.currentResolution.refreshRateRatio.value;
            return Unbound.Runtime.FrameTimings.UseMetal ? MathF.Round((float)rate) : (float)rate;
        }

        public static ulong GetGpuTimerFrequency() => Unbound.Runtime.FrameTimings.TimerFrequency;

        public static ulong GetCpuTimerFrequency() =>
            Unbound.Runtime.FrameTimings.UseMetal
                ? Unbound.Runtime.FrameTimings.MetalCpuTimerFrequency
                : Unbound.Runtime.FrameTimings.TimerFrequency;
    }
}

namespace Unbound.Runtime
{
    using UnityEngine;

    /// <summary>The timings of the frames the engine ran, kept in a fixed ring (no allocation per
    /// frame). A frame's start, rendering and present are marked as they happen; it enters the
    /// ring when the next one starts, which gives its whole duration, and is reported
    /// <see cref="FrameTimings.DelayFrames"/> frames after it ran.</summary>
    internal sealed class FrameTimingRing
    {
        /// <summary>The frames that ended but are not reported yet: the delay less the frame
        /// that has just ended, which enters the ring when the current one starts.</summary>
        const int Withheld = FrameTimings.DelayFrames - 1;

        readonly FrameTiming[] m_Ring = new FrameTiming[FrameTimings.Capacity + Withheld];
        readonly ulong[] m_GpuFrameIds = new ulong[FrameTimings.Capacity + Withheld];
        readonly Func<ulong, ulong> m_ReadGpuFrameTimeNs;
        readonly object m_Lock = new object();
        int m_Count;
        int m_Next;
        bool m_InFrame;
        FrameTiming m_Current;
        ulong m_CurrentGpuFrameId;
        ulong m_RenderStart;
        double m_LatestGpuFrameTimeNs;

        internal double LatestGpuFrameTimeNs
        {
            get
            {
                lock (m_Lock) return m_LatestGpuFrameTimeNs;
            }
        }

        internal FrameTimingRing(Func<ulong, ulong> readGpuFrameTimeNs = null)
        {
            m_ReadGpuFrameTimeNs = readGpuFrameTimeNs;
        }

        static double Milliseconds(ulong from, ulong to) => to > from ? (to - from) / 1e6 : 0;

        internal void BeginFrame(ulong now, float widthScale = 1f, float heightScale = 1f)
        {
            if (m_InFrame)
            {
                m_Current.cpuFrameTime = Milliseconds(m_Current.frameStartTimestamp, now);
                int matured = -1;
                ulong maturedGpuFrameId = 0;
                int nextAfterPush = (m_Next + 1) % m_Ring.Length;
                int countAfterPush = m_Count < m_Ring.Length ? m_Count + 1 : m_Count;
                if (countAfterPush > Withheld)
                {
                    matured = (nextAfterPush - 1 - Withheld + m_Ring.Length) % m_Ring.Length;
                    // On frame 4->5 push, `matured` is already in m_Ring (pushed 3 frames ago).
                    maturedGpuFrameId = matured == m_Next ? m_CurrentGpuFrameId : m_GpuFrameIds[matured];
                }
                ulong maturedGpuNs = 0;
                if (maturedGpuFrameId != 0 && m_ReadGpuFrameTimeNs != null)
                    maturedGpuNs = m_ReadGpuFrameTimeNs(maturedGpuFrameId);
                lock (m_Lock)
                {
                    m_Ring[m_Next] = m_Current;
                    m_GpuFrameIds[m_Next] = m_CurrentGpuFrameId;
                    m_Next = nextAfterPush;
                    m_Count = countAfterPush;
                    if (matured >= 0)
                    {
                        if (maturedGpuNs > 0) m_Ring[matured].gpuFrameTime = maturedGpuNs / 1e6;
                        m_GpuFrameIds[matured] = 0;
                        m_LatestGpuFrameTimeNs = maturedGpuNs;
                    }
                }
            }
            m_Current = new FrameTiming { frameStartTimestamp = now, widthScale = widthScale, heightScale = heightScale };
            m_CurrentGpuFrameId = 0;
            m_RenderStart = 0;
            m_InFrame = true;
        }

        /// <summary>Associates the current frame with a 1-based rendered GPU frame sequence number.</summary>
        internal void MarkGpuFrameSubmitted(ulong gpuFrameId)
        {
            if (m_InFrame && gpuFrameId != 0) m_CurrentGpuFrameId = gpuFrameId;
        }

        /// <summary>The frame's rendering starts: its first submission.</summary>
        internal void BeginRendering(ulong now)
        {
            if (!m_InFrame) return;
            m_RenderStart = now;
            if (m_Current.firstSubmitTimestamp == 0) m_Current.firstSubmitTimestamp = now;
        }

        internal void EndRendering(ulong now)
        {
            if (!m_InFrame || m_RenderStart == 0) return;
            m_Current.cpuRenderThreadFrameTime += Milliseconds(m_RenderStart, now);
            m_RenderStart = 0;
        }

        /// <summary>The frame's work is done and it is handed to the window. On both Linux OpenGLCore
        /// and macOS Metal in Unity 6000.0.71f1, <c>cpuTimeFrameComplete</c> equals
        /// <c>cpuTimePresentCalled</c>.</summary>
        internal void Present(ulong now, uint syncInterval, float widthScale = 1f, float heightScale = 1f)
        {
            if (!m_InFrame) return;
            if (m_Current.firstSubmitTimestamp == 0) m_Current.firstSubmitTimestamp = now;
            m_Current.cpuTimePresentCalled = now;
            m_Current.cpuTimeFrameComplete = now;
            m_Current.cpuMainThreadFrameTime = Milliseconds(m_Current.frameStartTimestamp, now);
            m_Current.syncInterval = syncInterval;
            m_Current.widthScale = widthScale;
            m_Current.heightScale = heightScale;
        }

        internal uint Latest(uint numFrames, FrameTiming[] timings)
        {
            lock (m_Lock)
            {
                int reported = Math.Min(Math.Max(m_Count - Withheld, 0), FrameTimings.Capacity);
                uint count = Math.Min(numFrames, (uint)reported);
                int write = timings == null ? 0 : (int)Math.Min(count, (uint)timings.Length);
                for (int i = 0; i < write; i++) timings[i] = m_Ring[(m_Next - 1 - Withheld - i + 2 * m_Ring.Length) % m_Ring.Length];
                return count;
            }
        }
    }

    /// <summary>The engine's frame timings, marked by the main loop.</summary>
    internal static class FrameTimings
    {
        /// <summary>The Editor keeps 32 frames (asyncread timing.capacity).</summary>
        internal const int Capacity = 32;

        /// <summary>A frame is the newest timing four frames after it ran: in frame N's Update,
        /// frame N - 4 (asyncread timing.longFrame*; the Manual: "a set delay of four
        /// frames").</summary>
        internal const int DelayFrames = 4;

        /// <summary>Nanosecond timestamps (asyncread timing.cpuFrequency/gpuFrequency).</summary>
        internal const ulong TimerFrequency = 1_000_000_000;

        /// <summary>CPU timer frequency reported by the Unity 6000.0.71f1 macOS Metal Editor
        /// (<c>(ulong)(1.0 / 1e-9)</c>; tests/projects/macframetiming, asyncread metal.jsonl).</summary>
        internal const ulong MetalCpuTimerFrequency = 999_999_999;

        /// <summary>Whether the active device and release family use the measured macOS Metal
        /// frame-timing behaviour.</summary>
        internal static bool UseMetal =>
            Compat.FrameTimingMetalMeasured &&
            GraphicsDeviceProfile.Current.Type == UnityEngine.Rendering.GraphicsDeviceType.Metal;

        /// <summary>Whether the active graphics device reports hardware GPU frame timings from
        /// the native renderer (macOS Metal and Linux Vulkan; OpenGL Core reports 0).</summary>
        internal static bool HasNativeGpuFrameTime =>
            UseMetal ||
            GraphicsDeviceProfile.Current.Type == UnityEngine.Rendering.GraphicsDeviceType.Vulkan;

        static ulong ReadGpuFrameTimeNs(ulong gpuFrameId) =>
            HasNativeGpuFrameTime ? Native.GpuFrameTimeNs(gpuFrameId) : 0;

        internal static readonly FrameTimingRing Engine = new FrameTimingRing(ReadGpuFrameTimeNs);

        /// <summary>The newest matured frame's GPU time in nanoseconds (0 before maturity or when
        /// GPU timing is unavailable), backing the built-in <c>"GPU Frame Time"</c> counter.</summary>
        internal static double LatestGpuFrameTimeNs => Engine.LatestGpuFrameTimeNs;

        static ulong Now() => (ulong)((double)Stopwatch.GetTimestamp() * TimerFrequency / Stopwatch.Frequency);

        internal static void BeginFrame()
        {
            if (UseMetal) Engine.BeginFrame(Now(), ScalableBufferManager.widthScaleFactor, ScalableBufferManager.heightScaleFactor);
            else Engine.BeginFrame(Now());
        }

        internal static void MarkGpuFrameSubmitted()
        {
            if (HasNativeGpuFrameTime) Engine.MarkGpuFrameSubmitted(Native.GpuSubmittedFrameId());
        }

        internal static void BeginRendering() => Engine.BeginRendering(Now());

        internal static void EndRendering() => Engine.EndRendering(Now());

        /// <summary>On macOS Metal (Unity 6000.0.71f1, tests/projects/macframetiming),
        /// <c>syncInterval</c> is 1 regardless of <c>vSyncCount</c>. Elsewhere it reads the refresh
        /// rate of <c>Screen.currentResolution</c> without warning (asyncread timing.vSync*).</summary>
        internal static void Present()
        {
            if (UseMetal)
                Engine.Present(Now(), 1u, ScalableBufferManager.widthScaleFactor, ScalableBufferManager.heightScaleFactor);
            else
                Engine.Present(Now(), (uint)Math.Round(Screen.CurrentRefreshRateQuietly));
        }
    }
}
