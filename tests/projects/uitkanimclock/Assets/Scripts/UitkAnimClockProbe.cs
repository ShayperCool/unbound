using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Threading;
using UnityEngine;
using UnityEngine.UIElements;

public class UitkAnimClockProbe : MonoBehaviour
{
    static readonly BindingFlags F = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static;
    static long s_Clock;
    static long Clock() => s_Clock;

    static Type s_PanelType;
    static MethodInfo s_TimeSinceStartupMs;
    static MethodInfo s_DefaultTimeSinceStartupMs;
    static PropertyInfo s_TimeSinceStartupProp;
    static MethodInfo s_UpdateAnimations;
    static MethodInfo s_ApplyStyles;
    static PropertyInfo s_EditorTimeProp;

    PanelSettings m_PanelSettings;
    UIDocument m_Doc;
    readonly List<string> m_Rows = new List<string>();

    VisualElement m_ScaleElem;
    VisualElement m_CssElem;
    Stopwatch m_Wall;
    double m_StartGameTime;
    long m_StartPanelMs;
    double m_StartWallMs;
    int m_Phase;
    int m_Step = -2;
    bool m_Finished;

    struct LivePhase
    {
        public string Name;
        public int CaptureFps;
        public float TimeScale;
        public int SleepMs;
        public int Frames;
        public int DurationMs;
        public bool ExpectComplete;
    }

    static readonly LivePhase[] LivePhases =
    {
        new LivePhase { Name = "clock.captureFramerateFast", CaptureFps = 30, TimeScale = 1f, SleepMs = 0, Frames = 6, DurationMs = 400, ExpectComplete = false },
        new LivePhase { Name = "clock.captureFramerateSlow", CaptureFps = 30, TimeScale = 1f, SleepMs = 55, Frames = 5, DurationMs = 200, ExpectComplete = true },
        new LivePhase { Name = "clock.timeScaleScaled", CaptureFps = 0, TimeScale = 0.2f, SleepMs = 45, Frames = 6, DurationMs = 200, ExpectComplete = true },
    };

    static long PanelMs() => (long)s_TimeSinceStartupMs.Invoke(null, null);
    static long DefaultPanelMs() => (long)s_DefaultTimeSinceStartupMs.Invoke(null, null);
    static double EditorTime() => s_EditorTimeProp != null ? (double)s_EditorTimeProp.GetValue(null) : -1.0;

    static string Fmt(float x) => x.ToString("0.######", CultureInfo.InvariantCulture);

    void AddRow(string json) => m_Rows.Add(json);

    void Awake()
    {
        s_PanelType = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
        s_TimeSinceStartupMs = s_PanelType.GetMethod("TimeSinceStartupMs", F);
        s_DefaultTimeSinceStartupMs = s_PanelType.GetMethod("DefaultTimeSinceStartupMs", F);
        s_TimeSinceStartupProp = s_PanelType.GetProperty("TimeSinceStartup", F);
        s_UpdateAnimations = s_PanelType.GetMethod("UpdateAnimations", F);
        s_ApplyStyles = s_PanelType.GetMethod("ApplyStyles", F);
        var edApp = Type.GetType("UnityEditor.EditorApplication, UnityEditor");
        s_EditorTimeProp = edApp?.GetProperty("timeSinceStartup", F);

        m_PanelSettings = ScriptableObject.CreateInstance<PanelSettings>();
        m_Doc = gameObject.AddComponent<UIDocument>();
        m_Doc.panelSettings = m_PanelSettings;
        m_Wall = Stopwatch.StartNew();
    }

    void Start()
    {
        RecordClockDelegateAndFallback();
        RecordDeterministicUpdateAnimations();
        RecordScheduler();
    }

    void RecordScheduler()
    {
        var saved = s_TimeSinceStartupProp.GetValue(null);
        var root = m_Doc.rootVisualElement;
        var panel = root.panel;
        var update = panel.GetType().GetMethod("Update", F);
        var group = new VisualElement();
        var child = new VisualElement();
        group.Add(child);
        root.Add(group);
        try
        {
            s_Clock = 2000;
            s_TimeSinceStartupProp.SetValue(null, Delegate.CreateDelegate(s_TimeSinceStartupProp.PropertyType, typeof(UitkAnimClockProbe).GetMethod("Clock", F)));

            int paused = 0, resumed = 0, delayed = 0, nested = 0, moved = 0, self = 0, repeated = 0, until = 0;
            IVisualElementScheduledItem pause = null, resume = null, later = null, again = null, repeat = null;
            group.schedule.Execute(() =>
            {
                pause.Pause();
                resume.Pause();
                resume.Resume();
                later.ExecuteLater(10);
                group.schedule.Execute(() => nested++);
                child.RemoveFromHierarchy();
            });
            pause = group.schedule.Execute(() => paused++);
            resume = group.schedule.Execute(() => resumed++);
            later = group.schedule.Execute(() => delayed++);
            again = group.schedule.Execute(() => { self++; again.ExecuteLater(10); });
            repeat = group.schedule.Execute(() => { repeated++; if (repeated == 2) repeat.Pause(); }).Every(0);
            var bounded = group.schedule.Execute(() => until++).Until(() => until == 2);
            int everyTen = 0;
            group.schedule.Execute(() => everyTen++).Every(10);
            var detached = child.schedule.Execute(() => moved++);

            void Step(long t)
            {
                s_Clock = t;
                update.Invoke(panel, null);
                AddRow($"{{\"case\":\"scheduler.t{t}\",\"paused\":{paused},\"resumed\":{resumed},\"delayed\":{delayed},\"nested\":{nested},\"moved\":{moved},\"self\":{self},\"repeated\":{repeated},\"until\":{until},\"active\":\"{pause.isActive},{again.isActive},{repeat.isActive},{detached.isActive}\"}}");
                AddRow($"{{\"case\":\"scheduler.controls{t}\",\"untilActive\":{(bounded.isActive ? "true" : "false")},\"everyTen\":{everyTen}}}");
            }
            Step(2000);
            group.Add(child);
            Step(2001);
            pause.Resume();
            resume.Resume();
            Step(2010);
            Step(2020);
        }
        finally
        {
            group.RemoveFromHierarchy();
            s_TimeSinceStartupProp.SetValue(null, saved);
        }
    }

    void RecordClockDelegateAndFallback()
    {
        var saved = s_TimeSinceStartupProp.GetGetMethod(true)?.Invoke(null, null);
        bool hasDelegate = saved != null;
        long ed0 = (long)(EditorTime() * 1000.0);
        long pms = PanelMs();
        long ed1 = (long)(EditorTime() * 1000.0);
        bool matchesEditor = pms >= ed0 - 2 && pms <= ed1 + 2;
        AddRow($"{{\"case\":\"clock.editorDelegate\",\"hasDelegate\":{(hasDelegate ? "true" : "false")},\"matchesEditor\":{(matchesEditor ? "true" : "false")}}}");

        try
        {
            s_TimeSinceStartupProp.SetValue(null, null);
            long def0 = DefaultPanelMs();
            long rt0 = (long)(Time.realtimeSinceStartup * 1000f);
            long nullPms = PanelMs();
            long def1 = DefaultPanelMs();
            long rt1 = (long)(Time.realtimeSinceStartup * 1000f);
            bool matchesDefault = nullPms >= def0 - 2 && nullPms <= def1 + 2;
            bool matchesRealtime = nullPms >= rt0 - 2 && nullPms <= rt1 + 2;
            AddRow($"{{\"case\":\"clock.nullFallback\",\"matchesDefault\":{(matchesDefault ? "true" : "false")},\"matchesRealtime\":{(matchesRealtime ? "true" : "false")}}}");
        }
        finally
        {
            s_TimeSinceStartupProp.SetValue(null, saved);
        }
    }

    void RecordDeterministicUpdateAnimations()
    {
        var saved = s_TimeSinceStartupProp.GetGetMethod(true)?.Invoke(null, null);
        var root = m_Doc.rootVisualElement;
        var container = new VisualElement { name = "det-container" };
        root.Add(container);
        try
        {
            s_Clock = 1000;
            s_TimeSinceStartupProp.SetValue(null, Delegate.CreateDelegate(s_TimeSinceStartupProp.PropertyType, typeof(UitkAnimClockProbe).GetMethod("Clock", F)));

            var modal = new VisualElement { name = "modal" };
            modal.style.width = 200;
            modal.style.height = 200;
            modal.style.display = DisplayStyle.None;
            container.Add(modal);

            var css = new VisualElement { name = "css" };
            css.style.width = 100;
            css.style.height = 100;
            css.style.opacity = 1f;
            css.style.transitionProperty = new List<StylePropertyName> { new StylePropertyName("opacity") };
            css.style.transitionDuration = new List<TimeValue> { new TimeValue(200, TimeUnit.Millisecond) };
            css.style.transitionTimingFunction = new List<EasingFunction> { EasingMode.Linear };
            container.Add(css);

            var panel = root.panel;
            s_ApplyStyles.Invoke(panel, null);
            s_UpdateAnimations.Invoke(panel, null);

            modal.style.display = DisplayStyle.Flex;
            modal.transform.scale = new Vector3(0.1f, 0.1f, 0.1f);
            var anim = modal.experimental.animation.Scale(1f, 200).KeepAlive();
            css.style.opacity = 0f;
            s_ApplyStyles.Invoke(panel, null);

            AddRow($"{{\"case\":\"update.afterStart\",\"t\":{s_Clock},\"scale\":{Fmt(modal.resolvedStyle.scale.value.x)},\"running\":{(anim.isRunning ? "true" : "false")},\"opacity\":{Fmt(css.resolvedStyle.opacity)}}}");

            foreach (long t in new long[] { 1000, 1033, 1066, 1100, 1133, 1166, 1200, 1233 })
            {
                s_Clock = t;
                s_UpdateAnimations.Invoke(panel, null);
                AddRow($"{{\"case\":\"update.t{t}\",\"t\":{t},\"scale\":{Fmt(modal.resolvedStyle.scale.value.x)},\"running\":{(anim.isRunning ? "true" : "false")},\"opacity\":{Fmt(css.resolvedStyle.opacity)}}}");
            }
            anim.Recycle();
        }
        finally
        {
            container.RemoveFromHierarchy();
            s_TimeSinceStartupProp.SetValue(null, saved);
        }
    }

    void SetupPhaseElements(int durationMs)
    {
        m_ScaleElem?.RemoveFromHierarchy();
        m_CssElem?.RemoveFromHierarchy();
        var root = m_Doc.rootVisualElement;

        m_ScaleElem = new VisualElement { name = "live-scale" };
        m_ScaleElem.style.width = 100;
        m_ScaleElem.style.height = 100;
        m_ScaleElem.style.display = DisplayStyle.None;
        root.Add(m_ScaleElem);

        m_CssElem = new VisualElement { name = "live-css" };
        m_CssElem.style.width = 100;
        m_CssElem.style.height = 100;
        m_CssElem.style.opacity = 1f;
        m_CssElem.style.transitionProperty = new List<StylePropertyName> { new StylePropertyName("opacity") };
        m_CssElem.style.transitionDuration = new List<TimeValue> { new TimeValue(durationMs, TimeUnit.Millisecond) };
        m_CssElem.style.transitionTimingFunction = new List<EasingFunction> { EasingMode.Linear };
        root.Add(m_CssElem);
    }

    void Update()
    {
        if (m_Finished) return;
        var p = LivePhases[m_Phase];
        if (m_Step == -2)
        {
            Time.captureFramerate = p.CaptureFps;
            Time.timeScale = p.TimeScale;
            SetupPhaseElements(p.DurationMs);
            return;
        }
        if (m_Step == -1) return;
        if (m_Step == 0)
        {
            m_StartGameTime = Time.timeAsDouble;
            m_StartPanelMs = PanelMs();
            m_StartWallMs = m_Wall.Elapsed.TotalMilliseconds;
            m_ScaleElem.style.display = DisplayStyle.Flex;
            m_ScaleElem.transform.scale = new Vector3(0.1f, 0.1f, 0.1f);
            m_ScaleElem.experimental.animation.Scale(1f, p.DurationMs);
            m_CssElem.style.opacity = 0f;
            return;
        }
        if (p.SleepMs > 0) Thread.Sleep(p.SleepMs);
    }

    void LateUpdate()
    {
        if (m_Finished) return;
        var p = LivePhases[m_Phase];
        if (m_Step == p.Frames)
        {
            double gameMs = (Time.timeAsDouble - m_StartGameTime) * 1000.0;
            long panelMs = PanelMs() - m_StartPanelMs;
            double wallMs = m_Wall.Elapsed.TotalMilliseconds - m_StartWallMs;
            float sc = m_ScaleElem.resolvedStyle.scale.value.x;
            float op = m_CssElem.resolvedStyle.opacity;

            bool panelTracksWall = Math.Abs(panelMs - wallMs) <= 25.0;
            float ratio = Mathf.Clamp01(panelMs / (float)p.DurationMs);
            float expectedScale = 0.1f + 0.9f * (ratio * (2f - ratio));
            bool scaleMatchesPanel = Mathf.Abs(sc - expectedScale) <= 0.06f;

            if (p.ExpectComplete)
            {
                bool gameBelowDuration = gameMs < p.DurationMs - 15.0;
                bool panelAtLeastDuration = panelMs >= p.DurationMs;
                bool scaleDone = Mathf.Abs(sc - 1f) < 1e-4f;
                bool cssDone = Mathf.Abs(op) < 1e-4f;
                AddRow($"{{\"case\":\"{p.Name}\",\"gameBelowDuration\":{(gameBelowDuration ? "true" : "false")},\"panelAtLeastDuration\":{(panelAtLeastDuration ? "true" : "false")},\"panelTracksWall\":{(panelTracksWall ? "true" : "false")},\"scaleDone\":{(scaleDone ? "true" : "false")},\"cssDone\":{(cssDone ? "true" : "false")}}}");
            }
            else
            {
                bool gameAtLeast195 = gameMs >= 195.0;
                bool scaleNotComplete = sc < 0.99f;
                AddRow($"{{\"case\":\"{p.Name}\",\"gameAtLeast195\":{(gameAtLeast195 ? "true" : "false")},\"panelTracksWall\":{(panelTracksWall ? "true" : "false")},\"scaleMatchesPanel\":{(scaleMatchesPanel ? "true" : "false")},\"scaleNotComplete\":{(scaleNotComplete ? "true" : "false")}}}");
            }

            m_Phase++;
            m_Step = -2;
            if (m_Phase >= LivePhases.Length)
            {
                Time.captureFramerate = 0;
                Time.timeScale = 1f;
                m_Finished = true;
                AddRow("{\"case\":\"complete\",\"value\":1}");
                var outPath = Environment.GetEnvironmentVariable("UITK_ANIM_CLOCK_OUT");
                File.WriteAllLines(outPath, m_Rows);
#if UNITY_EDITOR
                UnityEditor.EditorApplication.Exit(0);
#else
                Application.Quit();
#endif
            }
            return;
        }
        m_Step++;
    }
}
