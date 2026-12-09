using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class TimeTests
    {
        [Fact]
        public void AHitchIsClampedOnTheGameClockOnly()
        {
            // Measured on the 6000.0 Editor: after loading hitches unscaledTime equals
            // realtimeSinceStartup while time lags by what maximumDeltaTime cut off.
            var (time, unscaled, frames) = (Time.s_Time, Time.s_UnscaledTime, Time.s_FrameCount);
            try
            {
                if (Time.s_FrameCount == 0) Time.s_FrameCount = 1;
                double t0 = Time.timeAsDouble, u0 = Time.unscaledTimeAsDouble;
                Time.BeginFrame(2.0);
                Assert.Equal(2.0, Time.unscaledTimeAsDouble - u0, 3);
                Assert.Equal(2f, Time.unscaledDeltaTime, 3);
                Assert.Equal(Time.maximumDeltaTime, (float)(Time.timeAsDouble - t0), 3);
                Assert.Equal(Time.maximumDeltaTime, Time.deltaTime, 3);
            }
            finally
            {
                (Time.s_Time, Time.s_UnscaledTime, Time.s_FrameCount) = (time, unscaled, frames);
            }
        }

        const double Step = 1.0 / 60;

        /// <summary>The wall time since <paramref name="wall"/> was restarted, just before the
        /// latest frame began, read after the clock read it bounds: the most real time a fixed-step
        /// frame can have counted by then. Within a frame the clock follows the wall clock, so a
        /// read is ahead of the frame's start by the time the thread took to get there, which a
        /// loaded machine stretches; that, and nothing the frames themselves add, is allowed.</summary>
        static double InFrame(System.Diagnostics.Stopwatch wall) => wall.Elapsed.TotalSeconds + 1e-9;

        /// <summary>Runs <paramref name="body"/> from a first frame (fixed-step when
        /// <paramref name="fixedStep"/> is not 0), then puts the clocks back.</summary>
        static void FromFirstFrame(double fixedStep, System.Action body)
        {
            var saved = new System.Collections.Generic.Dictionary<System.Reflection.FieldInfo, object>();
            foreach (var field in typeof(Time).GetFields(System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic))
                if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive) saved[field] = field.GetValue(null);
            try
            {
                Time.s_FrameCount = 0;
                Time.s_Time = Time.s_UnscaledTime = 0;
                Time.s_PlayClockStarted = false;
                Time.BeginFrame(0, fixedStep);
                body();
            }
            finally { foreach (var pair in saved) pair.Key.SetValue(null, pair.Value); }
        }

        /// <summary>Paused or Edit mode host frames move fixed-step real time by a step each
        /// (unscaledTime stands still), and the frames after them go on from there.</summary>
        [Fact]
        public void FixedStepRealTimeMovesThroughPausedFrames()
        {
            FromFirstFrame(Step, () =>
            {
                var wall = System.Diagnostics.Stopwatch.StartNew();
                Time.BeginFrame(Step, Step);
                double before = Time.realtimeSinceStartupAsDouble, intoFirst = InFrame(wall);
                for (int i = 0; i < 3; i++)
                {
                    wall.Restart();
                    Time.HostFrameOutsidePlay(Step);
                }
                double paused = Time.realtimeSinceStartupAsDouble;
                Assert.InRange(paused - before, 3 * Step - intoFirst, 3 * Step + InFrame(wall));
                wall.Restart();
                Time.BeginFrame(Step, Step);
                double resumed = Time.realtimeSinceStartupAsDouble;
                Assert.InRange(resumed - Time.unscaledTimeAsDouble, 3 * Step - 1e-9, 3 * Step + InFrame(wall));
                Assert.True(resumed >= paused);
            });
        }

        /// <summary>Under --fixed-fps a frame lasts its step of real time, as it does for
        /// unscaledTime: frames slower than their step on the wall clock (a scripted tap's press
        /// and release read realtimeSinceStartup against the press's unscaledTime) leave the two
        /// clocks together, and the clock never goes back.</summary>
        [Fact]
        public void FixedStepRealTimeFollowsTheFramesThroughSlowFrames()
        {
            FromFirstFrame(Step, () =>
            {
                var wall = System.Diagnostics.Stopwatch.StartNew();
                for (int frame = 1; frame <= 3; frame++)
                {
                    System.Threading.Thread.Sleep(40); // a frame over twice as slow as its step
                    double late = Time.realtimeSinceStartupAsDouble;
                    // (At most the next frame's start: the read that finds the step used up.)
                    Assert.InRange(late - Time.unscaledTimeAsDouble, 0, Step + 1e-9);
                    wall.Restart();
                    Time.BeginFrame(Step, Step);
                    double start = Time.realtimeSinceStartupAsDouble;
                    Assert.InRange(start - Time.unscaledTimeAsDouble, 0, InFrame(wall));
                    Assert.True(start >= late, $"{start} after {late}");
                }
                // The three 40 ms frames moved the clock by their steps, not by the wall time.
                double end = Time.realtimeSinceStartupAsDouble;
                Assert.InRange(end, 3 * Step, 3 * Step + InFrame(wall));
            });
        }

        /// <summary>A script that waits in one frame for more real time than the step still sees
        /// it pass; the next frame starts no earlier than what it saw, and the following frames
        /// hold the clock until unscaledTime catches up with it, even when each of them is read
        /// late.</summary>
        [Fact]
        public void FixedStepRealTimeEndsAWaitLongerThanTheStep()
        {
            FromFirstFrame(Step, () =>
            {
                Time.BeginFrame(Step, Step);
                double start = Time.realtimeSinceStartupAsDouble, now = start;
                int reads = 0;
                while (now < start + 3 * Step)
                {
                    double next = Time.realtimeSinceStartupAsDouble;
                    Assert.True(next > now || reads == 0 || next == now, "real time went back");
                    now = next;
                    Assert.True(++reads < 1_000_000, "the wait does not end");
                }
                Time.BeginFrame(Step, Step);
                double after = Time.realtimeSinceStartupAsDouble;
                Assert.True(after >= now);
                Assert.True(after - Time.unscaledTimeAsDouble > Step, "the wait moved real time ahead");
                var wall = System.Diagnostics.Stopwatch.StartNew();
                for (int frame = 0; frame < 4; frame++)
                {
                    System.Threading.Thread.Sleep(20); // read late in a slow frame
                    double late = Time.realtimeSinceStartupAsDouble;
                    Assert.True(late >= after, "real time went back");
                    after = late;
                    wall.Restart();
                    Time.BeginFrame(Step, Step);
                }
                double caughtUp = Time.realtimeSinceStartupAsDouble;
                Assert.InRange(caughtUp - Time.unscaledTimeAsDouble, 0, InFrame(wall));
            });
        }

        /// <summary>Frames that follow the wall clock keep real time as the wall clock does: a slow
        /// frame moves it by the time it took.</summary>
        [Fact]
        public void WallClockRealTimeCountsSlowFrames()
        {
            FromFirstFrame(0, () =>
            {
                Time.BeginFrame(Step);
                double start = Time.realtimeSinceStartupAsDouble;
                System.Threading.Thread.Sleep(40);
                Time.BeginFrame(Step);
                Assert.True(Time.realtimeSinceStartupAsDouble - start >= 0.039, $"{Time.realtimeSinceStartupAsDouble - start}");
                Assert.InRange(Time.unscaledTimeAsDouble, 2 * Step - 1e-9, 2 * Step + 1e-9);
            });
        }

        static void WithSavedClocks(System.Action body)
        {
            var saved = new System.Collections.Generic.Dictionary<System.Reflection.FieldInfo, object>();
            foreach (var field in typeof(Time).GetFields(System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic))
                if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive) saved[field] = field.GetValue(null);
            try { body(); }
            finally { foreach (var pair in saved) pair.Key.SetValue(null, pair.Value); }
        }

        /// <summary>Matches the Unity 6000.0.71f1 Editor: Play-mode realtimeSinceStartup starts at
        /// PlayStarting() and advances monotonically through Awake into frame 0+ without resetting,
        /// while EditorApplication.timeSinceStartup stays monotonic across Play mode entries.</summary>
        [Fact]
        public void PlayStartRealtimeAndEditorClockStayMonotonicAcrossFrame0()
        {
            WithSavedClocks(() =>
            {
                double edBeforePlay = UnityEditor.EditorApplication.timeSinceStartup;
                Time.s_FrameCount = 0;
                Time.s_Time = Time.s_UnscaledTime = 0;
                Time.PlayStarting();

                System.Threading.Thread.Sleep(40);
                double awakeReal = Time.realtimeSinceStartupAsDouble;
                double awakeEd = UnityEditor.EditorApplication.timeSinceStartup;
                long awakePanelMs = UnityEngine.UIElements.Panel.TimeSinceStartupMs();
                Assert.True(awakeReal >= 0.03, $"expected awake realtime >= 30ms, got {awakeReal}");
                Assert.True(awakeEd >= edBeforePlay + 0.03, $"expected editor clock monotonic across PlayStarting: {edBeforePlay} -> {awakeEd}");

                // Frame 0 followed by a captureFramerate=30 step (1/30 s).
                Time.BeginFrame(0, 0);
                double f0Real = Time.realtimeSinceStartupAsDouble;
                double f0Ed = UnityEditor.EditorApplication.timeSinceStartup;
                long f0PanelMs = UnityEngine.UIElements.Panel.TimeSinceStartupMs();
                Assert.True(f0Real >= awakeReal, $"realtime jumped backwards at frame 0: {awakeReal} -> {f0Real}");
                Assert.True(f0Ed >= awakeEd, $"editor time jumped backwards at frame 0: {awakeEd} -> {f0Ed}");
                Assert.True(f0PanelMs >= awakePanelMs, $"panel clock jumped backwards at frame 0: {awakePanelMs} -> {f0PanelMs}");

                Time.BeginFrame(1.0 / 30.0, 0);
                // BeginFrame advances from frame 0's start (s_FrameRealtime), which was at least awakeReal.
                Assert.True(Time.realtimeSinceStartupAsDouble >= awakeReal + 1.0 / 30.0 - 1e-6);
                Assert.True(UnityEditor.EditorApplication.timeSinceStartup >= awakeEd + 1.0 / 30.0 - 1e-6);
                Assert.True(UnityEngine.UIElements.Panel.TimeSinceStartupMs() >= awakePanelMs + 32);

                // Entering Play mode a second time resets Play-mode realtimeSinceStartup,
                // while EditorApplication.timeSinceStartup continues monotonically.
                double edBeforeSecondPlay = UnityEditor.EditorApplication.timeSinceStartup;
                Time.s_FrameCount = 0;
                Time.PlayStarting();
                Assert.True(Time.realtimeSinceStartupAsDouble < f0Real);
                Assert.True(UnityEditor.EditorApplication.timeSinceStartup >= edBeforeSecondPlay - 1e-9);
            });
        }

        /// <summary>Under --fixed-fps, a pre-frame-0 read during Awake is carried into frame 0 so
        /// neither realtimeSinceStartup nor EditorApplication.timeSinceStartup moves backwards.</summary>
        [Fact]
        public void PlayStartFixedStepRealtimeDoesNotJumpBackwardsAtFrame0()
        {
            WithSavedClocks(() =>
            {
                Time.s_FrameCount = 0;
                Time.s_Time = Time.s_UnscaledTime = 0;
                Time.PlayStarting();
                System.Threading.Thread.Sleep(30);

                double preReal = Time.realtimeSinceStartupAsDouble;
                double preEd = UnityEditor.EditorApplication.timeSinceStartup;
                Assert.True(preReal >= 0.02);

                Time.BeginFrame(0, Step);
                double f0Real = Time.realtimeSinceStartupAsDouble;
                double f0Ed = UnityEditor.EditorApplication.timeSinceStartup;
                Assert.True(f0Real >= preReal, $"fixed-step realtime jumped backwards: {preReal} -> {f0Real}");
                Assert.True(f0Ed >= preEd, $"fixed-step editor time jumped backwards: {preEd} -> {f0Ed}");

                Time.BeginFrame(Step, Step);
                Assert.True(Time.realtimeSinceStartupAsDouble >= preReal + Step - 1e-6);
                Assert.True(Time.realtimeSinceStartupAsDouble >= f0Real);
            });
        }

        /// <summary>An ExecuteLater callback and CSS opacity transition scheduled during pre-frame-0
        /// Awake run promptly once frames begin under a fixed capture delta (e.g. captureFramerate=30),
        /// rather than stalling until the panel clock catches back up to boot duration.</summary>
        [Fact]
        public void PreFrameZeroScheduledExecuteLaterAndOpacityTransitionAdvanceWithoutStall()
        {
            WithSavedClocks(() =>
            {
                var panelType = typeof(UnityEngine.UIElements.VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
                var clockProp = panelType.GetProperty("TimeSinceStartup", System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
                var savedClock = clockProp.GetValue(null);
                clockProp.SetValue(null, null); // exercise the real default clock
                UnityEngine.UIElements.Panel panel = null;
                try
                {
                    Time.s_FrameCount = 0;
                    Time.s_Time = Time.s_UnscaledTime = 0;
                    Time.PlayStarting();
                    // Simulate slow scene boot before Awake registers the UIElements schedule.
                    System.Threading.Thread.Sleep(60);

                    var dispatcher = (UnityEngine.UIElements.EventDispatcher)typeof(UnityEngine.UIElements.EventDispatcher)
                        .GetMethod("CreateDefault", System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)
                        .Invoke(null, null);
                    panel = (UnityEngine.UIElements.Panel)System.Activator.CreateInstance(
                        panelType,
                        System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance,
                        null,
                        new object[] { null, UnityEngine.UIElements.ContextType.Player, dispatcher, null },
                        null);

                    var blocker = new UnityEngine.UIElements.VisualElement { name = "Blocker" };
                    blocker.style.width = 100;
                    blocker.style.height = 100;
                    blocker.style.opacity = 1f;
                    blocker.style.transitionProperty = new System.Collections.Generic.List<UnityEngine.UIElements.StylePropertyName> { new UnityEngine.UIElements.StylePropertyName("opacity") };
                    blocker.style.transitionDuration = new System.Collections.Generic.List<UnityEngine.UIElements.TimeValue> { new UnityEngine.UIElements.TimeValue(100, UnityEngine.UIElements.TimeUnit.Millisecond) };
                    blocker.style.transitionTimingFunction = new System.Collections.Generic.List<UnityEngine.UIElements.EasingFunction> { UnityEngine.UIElements.EasingMode.Linear };
                    panel.visualTree.Add(blocker);

                    int callbackFrame = -1;
                    bool transitionStarted = false;
                    blocker.RegisterCallback<UnityEngine.UIElements.TransitionStartEvent>(_ => transitionStarted = true);
                    int currentFrame = -1;
                    blocker.schedule.Execute(() =>
                    {
                        callbackFrame = currentFrame;
                        blocker.style.opacity = 0f;
                    }).ExecuteLater(30);

                    // Frame 0 + 6 frames at 1/30 s (~200 ms simulated captureFramerate=30).
                    void TickPanel()
                    {
                        panel.uaScheduler.UpdateScheduledEvents();
                        panel.ApplyStyles();
                        panel.ValidateLayout();
                        panel.UpdateAnimations();
                    }
                    Time.BeginFrame(0, 0);
                    currentFrame = 0;
                    TickPanel();

                    for (int f = 1; f <= 6; f++)
                    {
                        Time.BeginFrame(1.0 / 30.0, 0);
                        currentFrame = f;
                        TickPanel();
                    }

                    Assert.InRange(callbackFrame, 0, 2);
                    Assert.True(transitionStarted, "expected CSS opacity transition to start after ExecuteLater fired");
                    Assert.True(blocker.resolvedStyle.opacity < 0.05f, $"expected opacity to finish fading, got {blocker.resolvedStyle.opacity}");
                }
                finally
                {
                    panel?.Dispose();
                    clockProp.SetValue(null, savedClock);
                }
            });
        }

        /// <summary>Calling ExecuteLater on a repeating scheduled item resets its last-run timestamp
        /// so it fires at the new delay (even when shorter than intervalMs) with TimerState.start
        /// equal to the reschedule time instead of being blocked by a stale lastMs.</summary>
        [Fact]
        public void ScheduledItemExecuteLaterResetsLastMsForRepeatingItem()
        {
            var panelType = typeof(UnityEngine.UIElements.VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
            var clockProp = panelType.GetProperty("TimeSinceStartup", System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
            var savedClock = clockProp.GetValue(null);
            long now = 1000;
            UnityEngine.UIElements.Panel panel = null;
            try
            {
                clockProp.SetValue(null, new UnityEngine.UIElements.TimeMsFunction(() => now));
                var dispatcher = (UnityEngine.UIElements.EventDispatcher)typeof(UnityEngine.UIElements.EventDispatcher)
                    .GetMethod("CreateDefault", System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)
                    .Invoke(null, null);
                panel = (UnityEngine.UIElements.Panel)System.Activator.CreateInstance(
                    panelType,
                    System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance,
                    null,
                    new object[] { null, UnityEngine.UIElements.ContextType.Player, dispatcher, null },
                    null);

                var el = new UnityEngine.UIElements.VisualElement();
                panel.visualTree.Add(el);
                int runs = 0;
                UnityEngine.UIElements.TimerState lastState = default;
                var item = el.schedule.Execute(s => { lastState = s; runs++; }).Every(500);

                // First run at 1000, second run at 1500 (sets lastMs = 1500).
                panel.uaScheduler.UpdateScheduledEvents();
                now = 1500;
                panel.uaScheduler.UpdateScheduledEvents();
                Assert.Equal(2, runs);

                // Reschedule at 1550 with delay 200 (< intervalMs 500):
                // - must NOT fire at 1700 (150ms < 200ms)
                // - MUST fire at 1750 (200ms elapsed; without resetting lastMs = startMs,
                //   1750 - 1500 = 250ms < 500ms would block it and TimerState.start would stay 1500).
                now = 1550;
                item.ExecuteLater(200);
                now = 1700;
                panel.uaScheduler.UpdateScheduledEvents();
                Assert.Equal(2, runs);

                now = 1750;
                panel.uaScheduler.UpdateScheduledEvents();
                Assert.Equal(3, runs);
                Assert.Equal(1550, lastState.start);
                Assert.Equal(1750, lastState.now);
            }
            finally
            {
                panel?.Dispose();
                clockProp.SetValue(null, savedClock);
            }
        }
    }
}
