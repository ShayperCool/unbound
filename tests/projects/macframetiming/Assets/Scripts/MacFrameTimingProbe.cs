using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using System.Threading;
using UnityEngine;

/// <summary>
/// Measures <see cref="FrameTimingManager"/> and <see cref="FrameTiming"/> invariants on macOS
/// Metal, including hardware GPU frame time scaling between idle and heavy GPU passes,
/// <see cref="FrameTimingManager.GetVSyncsPerSecond"/>, timer frequencies, <c>syncInterval</c>,
/// dynamic resolution scale reporting, 4-frame delay, and 32-frame ring capacity.
/// </summary>
public class MacFrameTimingProbe : MonoBehaviour
{
    public static bool Finished;
    const string OutVariable = "MAC_FRAME_TIMING_OUT";
    const int LongFrameMs = 250;

    static readonly StringBuilder s_Output = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();

    static string Quote(string s)
    {
        var b = new StringBuilder("\"");
        foreach (char c in s)
        {
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c < 32) b.Append("\\u").Append(((int)c).ToString("x4"));
            else b.Append(c);
        }
        return b.Append('"').ToString();
    }

    static void Raw(string key, string json)
    {
        if (!s_Keys.Add(key)) json = Quote("duplicate key");
        s_Output.Append("{\"k\":").Append(Quote(key)).Append(",\"v\":").Append(json).Append("}\n");
    }

    static void Record(string key, string value) => Raw(key, Quote(value));
    static void Record(string key, long value) => Raw(key, value.ToString(CultureInfo.InvariantCulture));
    static void Record(string key, bool value) => Raw(key, value ? "true" : "false");

    static string Sign(double v) => v > 0 ? "+" : v == 0 ? "0" : "-";

    static string ScaleText(float w, float h) =>
        w.ToString("G", CultureInfo.InvariantCulture) + "x" + h.ToString("G", CultureInfo.InvariantCulture);

    static string Describe(FrameTiming t)
    {
        bool ordered = t.frameStartTimestamp <= t.firstSubmitTimestamp
            && t.firstSubmitTimestamp <= t.cpuTimePresentCalled
            && t.cpuTimePresentCalled <= t.cpuTimeFrameComplete;
        bool completeEqPresent = t.cpuTimeFrameComplete == t.cpuTimePresentCalled;
        return "cpu" + Sign(t.cpuFrameTime) + " main" + Sign(t.cpuMainThreadFrameTime)
            + " waitNonNeg:" + (t.cpuMainThreadPresentWaitTime >= 0.0)
            + " render" + Sign(t.cpuRenderThreadFrameTime)
            + " gpu" + Sign(t.gpuFrameTime)
            + " start" + Sign(t.frameStartTimestamp) + " submit" + Sign(t.firstSubmitTimestamp)
            + " present" + Sign(t.cpuTimePresentCalled) + " complete" + Sign(t.cpuTimeFrameComplete)
            + " ordered:" + ordered
            + " completeEqPresent:" + completeEqPresent
            + " scale:" + ScaleText(t.widthScale, t.heightScale)
            + " sync:" + t.syncInterval.ToString(CultureInfo.InvariantCulture);
    }

    static bool VSyncsEqualsRoundedRefresh()
    {
        float vsyncs = FrameTimingManager.GetVSyncsPerSecond();
        float rounded = Mathf.Round((float)Screen.currentResolution.refreshRateRatio.value);
        return Mathf.Approximately(vsyncs, rounded);
    }

    static double Median(List<double> values)
    {
        var copy = new List<double>(values);
        copy.Sort();
        return copy[copy.Count / 2];
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVariable))) return;
        Finished = false;
        s_Output.Clear();
        s_Keys.Clear();
        Application.runInBackground = true;
        Application.targetFrameRate = 30;
        var go = new GameObject("MacFrameTimingProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<MacFrameTimingProbe>();
    }

    readonly FrameTiming[] m_Timings = new FrameTiming[8];
    readonly FrameTiming[] m_Many = new FrameTiming[256];
    readonly List<double> m_IdleGpu = new List<double>();
    readonly List<double> m_HeavyGpu = new List<double>();

    Material m_HeavyMat;
    RenderTexture m_HeavyRt;
    int m_Frame;
    bool m_HeavyActive;
    bool m_AutoCaptured;
    bool m_CaptureNoEffect = true;
    bool m_GrowsByOne = true;
    bool m_IdleCompleteEqPresent = true;
    bool m_HeavyCompleteEqPresent = true;
    uint m_Previous = uint.MaxValue;
    int m_LongFrameNewestAt = -1;

    void Start()
    {
        var camGo = new GameObject("ProbeCamera");
        var cam = camGo.AddComponent<Camera>();
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0.1f, 0.2f, 0.4f, 1f);

        var shader = Shader.Find("Hidden/MacFrameTimingHeavyGpu");
        if (shader == null)
        {
            Record("error", "missing Hidden/MacFrameTimingHeavyGpu shader");
            Finish();
            return;
        }
        m_HeavyMat = new Material(shader);
        m_HeavyRt = new RenderTexture(512, 512, 0, RenderTextureFormat.ARGB32);
        m_HeavyRt.Create();

        Camera.onPostRender += OnCamPostRender;

        Record("metal.device", SystemInfo.graphicsDeviceType.ToString());
        Record("timing.enabled", FrameTimingManager.IsFeatureEnabled());
        Record("timing.cpuFrequency", (long)FrameTimingManager.GetCpuTimerFrequency());
        Record("timing.gpuFrequency", (long)FrameTimingManager.GetGpuTimerFrequency());
        Record("timing.vsyncsPositive", FrameTimingManager.GetVSyncsPerSecond() > 0f);
        Record("timing.vsyncsEqualsRoundedRefresh", VSyncsEqualsRoundedRefresh());
        Record("timing.zeroFrames", FrameTimingManager.GetLatestTimings(0, m_Timings));
        Record("timing.default", Describe(new FrameTiming()));
    }

    void OnCamPostRender(Camera cam)
    {
        if (!m_HeavyActive || cam.name != "ProbeCamera" || m_HeavyMat == null || m_HeavyRt == null) return;
        m_HeavyMat.SetInt("_Iterations", 2000);
        for (int i = 0; i < 8; i++)
            Graphics.Blit(null, m_HeavyRt, m_HeavyMat);
    }

    void Update()
    {
        if (Finished) return;
        m_Frame++;

        // Frames 1..10: do not call CaptureFrameTimings() to verify automatic capture.
        if (m_Frame <= 10)
        {
            uint count = FrameTimingManager.GetLatestTimings(256, m_Many);
            if (count > 0) m_AutoCaptured = true;
            if (m_Previous != uint.MaxValue && (count < m_Previous || count > m_Previous + 1)) m_GrowsByOne = false;
            m_Previous = count;
            return;
        }

        // Frames 11..15: verify CaptureFrameTimings() has no effect on available count.
        if (m_Frame <= 15)
        {
            uint before = FrameTimingManager.GetLatestTimings(256, m_Many);
            FrameTimingManager.CaptureFrameTimings();
            uint after = FrameTimingManager.GetLatestTimings(256, m_Many);
            if (before != after) m_CaptureNoEffect = false;
            if (m_Previous != uint.MaxValue && (after < m_Previous || after > m_Previous + 1)) m_GrowsByOne = false;
            m_Previous = after;
            return;
        }

        if (m_Frame == 16)
        {
            Record("timing.autoCaptureWithoutCall", m_AutoCaptured);
            Record("timing.captureNoEffect", m_CaptureNoEffect);
            Record("timing.growsAtMostOnePerFrame", m_GrowsByOne);
            uint count = FrameTimingManager.GetLatestTimings(8, m_Timings);
            Record("timing.countAfter15", count);
            Record("timing.countOf2", FrameTimingManager.GetLatestTimings(2, m_Timings));
            Record("timing.newestFirst", count > 1 && m_Timings[0].frameStartTimestamp > m_Timings[1].frameStartTimestamp);
            double spanSec = count > 0
                ? (m_Timings[0].cpuTimeFrameComplete - m_Timings[0].frameStartTimestamp) / (double)FrameTimingManager.GetCpuTimerFrequency()
                : -1.0;
            Record("timing.latestSpanUnderOneSecond", count > 0 && spanSec >= 0.0 && spanSec < 1.0);
            if (count > 0) Record("timing.vSync1.latest", Describe(m_Timings[0]));
            Record("timing.vSync1.vsyncsEqualsRoundedRefresh", VSyncsEqualsRoundedRefresh());
            QualitySettings.vSyncCount = 0;
            return;
        }

        if (m_Frame == 24)
        {
            uint count = FrameTimingManager.GetLatestTimings(1, m_Timings);
            if (count > 0) Record("timing.vSync0.latest", Describe(m_Timings[0]));
            Record("timing.vSync0.vsyncsEqualsRoundedRefresh", VSyncsEqualsRoundedRefresh());
            QualitySettings.vSyncCount = 2;
            return;
        }

        if (m_Frame == 32)
        {
            uint count = FrameTimingManager.GetLatestTimings(1, m_Timings);
            if (count > 0) Record("timing.vSync2.latest", Describe(m_Timings[0]));
            Record("timing.vSync2.vsyncsEqualsRoundedRefresh", VSyncsEqualsRoundedRefresh());
            QualitySettings.vSyncCount = 1;
            ScalableBufferManager.ResizeBuffers(0.5f, 0.75f);
            return;
        }

        if (m_Frame == 40)
        {
            uint count = FrameTimingManager.GetLatestTimings(1, m_Timings);
            Record("timing.resizedScale", count > 0 ? ScaleText(m_Timings[0].widthScale, m_Timings[0].heightScale) : "none");
            ScalableBufferManager.ResizeBuffers(1f, 1f);
            return;
        }

        if (m_Frame == 48)
        {
            uint count = FrameTimingManager.GetLatestTimings(1, m_Timings);
            Record("timing.restoredScale", count > 0 ? ScaleText(m_Timings[0].widthScale, m_Timings[0].heightScale) : "none");
            return;
        }

        // Idle GPU control: sample frames 54..58 (representing idle frames 50..54).
        if (m_Frame >= 54 && m_Frame <= 58)
        {
            if (FrameTimingManager.GetLatestTimings(1, m_Timings) > 0)
            {
                m_IdleGpu.Add(m_Timings[0].gpuFrameTime);
                if (m_Timings[0].cpuTimeFrameComplete != m_Timings[0].cpuTimePresentCalled)
                    m_IdleCompleteEqPresent = false;
            }
            return;
        }

        // Sustained heavy GPU workload on frames 60..66.
        m_HeavyActive = m_Frame >= 60 && m_Frame <= 66;

        // Sample steady-state heavy window at frames 64..68 (covers both 3- and 4-frame GPU alignment).
        if (m_Frame >= 64 && m_Frame <= 68)
        {
            if (FrameTimingManager.GetLatestTimings(1, m_Timings) > 0)
            {
                m_HeavyGpu.Add(m_Timings[0].gpuFrameTime);
                if (m_Timings[0].cpuTimeFrameComplete != m_Timings[0].cpuTimePresentCalled)
                    m_HeavyCompleteEqPresent = false;
            }
            return;
        }

        if (m_Frame == 69)
        {
            bool idleAllPos = m_IdleGpu.Count == 5;
            foreach (double v in m_IdleGpu) if (!(v > 0.0)) idleAllPos = false;
            bool heavyAllPos = m_HeavyGpu.Count == 5;
            foreach (double v in m_HeavyGpu) if (!(v > 0.0)) heavyAllPos = false;
            double idleMed = m_IdleGpu.Count > 0 ? Median(m_IdleGpu) : 0.0;
            double heavyMed = m_HeavyGpu.Count > 0 ? Median(m_HeavyGpu) : 0.0;
            Record("gpu.idleAllPositive", idleAllPos);
            Record("gpu.idleCompleteEqPresent", m_IdleCompleteEqPresent);
            Record("gpu.heavyAllPositive", heavyAllPos);
            Record("gpu.heavyCompleteEqPresent", m_HeavyCompleteEqPresent);
            Record("gpu.heavyMedianGtIdleMedian", heavyMed > idleMed * 2.0 && heavyMed > 1.0);
            return;
        }

        // 4-frame delay check via 250ms CPU sleep on frame 72.
        if (m_Frame == 72)
        {
            Thread.Sleep(LongFrameMs);
            return;
        }

        if (m_Frame > 72 && m_Frame <= 82)
        {
            if (m_LongFrameNewestAt < 0 && FrameTimingManager.GetLatestTimings(1, m_Timings) > 0 && m_Timings[0].cpuFrameTime >= LongFrameMs)
                m_LongFrameNewestAt = m_Frame - 72;
            if (m_Frame < 82) return;

            uint capacity = FrameTimingManager.GetLatestTimings(256, m_Many);
            int index = -1;
            for (int i = 0; i < Math.Min((int)capacity, 16); i++)
            {
                if (m_Many[i].cpuFrameTime >= LongFrameMs) { index = i; break; }
            }

            // The Editor's 32-slot ring exposes 28 completed frames (indices 0..27) followed by
            // the 4 in-flight frames; check the 28 completed frames for structural invariants.
            int completed = Math.Min((int)capacity, 28);
            bool monotonic = capacity == 32 && completed == 28;
            bool allOrdered = capacity == 32 && completed == 28;
            bool allGpuPos = capacity == 32 && completed == 28;
            bool allWaitNonNeg = capacity == 32 && completed == 28;
            bool allSyncOne = capacity == 32 && completed == 28;
            for (int i = 0; i < completed; i++)
            {
                if (i + 1 < completed && !(m_Many[i].frameStartTimestamp > m_Many[i + 1].frameStartTimestamp))
                    monotonic = false;
                var t = m_Many[i];
                if (!(t.frameStartTimestamp <= t.firstSubmitTimestamp
                    && t.firstSubmitTimestamp <= t.cpuTimePresentCalled
                    && t.cpuTimePresentCalled == t.cpuTimeFrameComplete))
                    allOrdered = false;
                if (!(t.gpuFrameTime > 0.0)) allGpuPos = false;
                if (!(t.cpuMainThreadPresentWaitTime >= 0.0)) allWaitNonNeg = false;
                if (t.syncInterval != 1u) allSyncOne = false;
            }

            Record("timing.capacity", capacity);
            Record("timing.longFrameNewestAfter", m_LongFrameNewestAt);
            Record("timing.longFrameIndexAfter10", index);
            Record("timing.ringMonotonicNewestFirst", monotonic);
            Record("timing.ringAllOrdered", allOrdered);
            Record("timing.ringAllGpuPositive", allGpuPos);
            Record("timing.ringAllWaitNonNeg", allWaitNonNeg);
            Record("timing.ringAllSyncOne", allSyncOne);
            Finish();
        }
    }

    void Finish()
    {
        Camera.onPostRender -= OnCamPostRender;
        if (m_HeavyRt != null) { m_HeavyRt.Release(); Destroy(m_HeavyRt); m_HeavyRt = null; }
        if (m_HeavyMat != null) { Destroy(m_HeavyMat); m_HeavyMat = null; }
        Record("complete", true);
        File.WriteAllText(Environment.GetEnvironmentVariable(OutVariable), s_Output.ToString());
        Finished = true;
#if UNITY_EDITOR
        if (typeof(Camera).Assembly.GetType("Unbound.Runtime.FrameBuilder") == null)
            UnityEditor.EditorApplication.Exit(0);
#endif
    }
}
