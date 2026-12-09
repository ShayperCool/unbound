using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEngine.UIElements;
using UnityEngine.UIElements.Experimental;
using Xunit;

// Transition animations (VisualElement.experimental.animation) on a panel whose clock the tests
// drive. [doc] Unity 6000.0 Scripting API "ValueAnimation<T0>", "ITransitionAnimations", "Easing":
// durationMs, easingCurve (OutQuad by default), onAnimationCompleted, autoRecycle/KeepAlive,
// Recycle. The probe (tests/projects/uitkcollections, animations section) records the Editor's
// completion, recycling and StyleValues behaviour; these tests check the timing in between.
namespace UnityEngine.Tests
{
    [Collection("UXML custom controls")]
    public class UitkValueAnimationTests
    {
        sealed class ClockedPanel : IDisposable
        {
            static readonly PropertyInfo s_Clock = typeof(Panel).GetProperty("TimeSinceStartup", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            readonly object m_Saved;
            public long now;
            public readonly Panel panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);

            public ClockedPanel()
            {
                m_Saved = s_Clock.GetValue(null);
                s_Clock.SetValue(null, Delegate.CreateDelegate(s_Clock.PropertyType, this, typeof(ClockedPanel).GetMethod(nameof(Clock), BindingFlags.Instance | BindingFlags.NonPublic)));
                panel.visualTree.style.width = 200;
                panel.visualTree.style.height = 200;
            }

            long Clock() => now;

            public void Update()
            {
                panel.uaValueAnimations.Update();
                panel.ApplyStyles();
                panel.ValidateLayout();
            }

            public void Dispose() => s_Clock.SetValue(null, m_Saved);
        }

        [Fact]
        public void ValuesFollowTheEasedProgressOnThePanelClock()
        {
            using var c = new ClockedPanel { now = 1000 };
            var box = new VisualElement();
            c.panel.visualTree.Add(box);
            var values = new List<float>();
            int completed = 0;
            var anim = box.experimental.animation.Start(0f, 100f, 400, (e, v) => values.Add(v)).OnCompleted(() => completed++);
            c.Update();
            c.now = 1200;
            c.Update();
            c.Update(); // the same time: no new value
            c.now = 1400;
            c.Update();
            Assert.Equal(new[] { 0f, 75f, 100f }, values);
            Assert.Equal(1, completed);
            Assert.False(anim.isRunning);
            // Auto-recycled: the object refuses further use.
            Assert.Throws<InvalidOperationException>(() => anim.Start());
        }

        [Fact]
        public void KeptAnimationsRestartAndCustomEasingApplies()
        {
            using var c = new ClockedPanel { now = 0 };
            var box = new VisualElement();
            c.panel.visualTree.Add(box);
            var values = new List<float>();
            var anim = box.experimental.animation.Start(0f, 10f, 100, (e, v) => values.Add(v)).Ease(Easing.Linear).KeepAlive();
            c.now = 50;
            c.Update();
            c.now = 100;
            c.Update();
            Assert.False(anim.isRunning);
            anim.Start();
            c.now = 150;
            c.Update();
            Assert.Equal(new[] { 5f, 10f, 5f }, values);
            anim.Stop();
            anim.Recycle();
            Assert.Throws<InvalidOperationException>(() => anim.Stop());
        }

        [Fact]
        public void AnimationsTickOnlyWhileTheirElementIsInAPanel()
        {
            using var c = new ClockedPanel { now = 0 };
            var box = new VisualElement();
            var values = new List<float>();
            var anim = box.experimental.animation.Start(0f, 10f, 100, (e, v) => values.Add(v)).Ease(Easing.Linear);
            c.now = 50;
            c.Update();
            Assert.Empty(values);
            Assert.True(anim.isRunning);
            c.panel.visualTree.Add(box);
            c.Update();
            box.RemoveFromHierarchy();
            c.now = 80;
            c.Update();
            Assert.Equal(new[] { 5f }, values);
        }

        [Fact]
        public void StyleValuesAnimateFromTheResolvedStyle()
        {
            using var c = new ClockedPanel { now = 0 };
            var box = new VisualElement();
            box.style.paddingTop = 4;
            c.panel.visualTree.Add(box);
            c.Update();
            box.experimental.animation.Start(new StyleValues { paddingTop = 20, opacity = 0f }, 100).Ease(Easing.Linear);
            c.Update();
            c.now = 50;
            c.Update();
            Assert.Equal(12f, box.style.paddingTop.value.value);
            Assert.Equal(0.5f, box.style.opacity.value);
            c.now = 100;
            c.Update();
            Assert.Equal(20f, box.style.paddingTop.value.value);
            Assert.Equal(0f, box.style.opacity.value);
        }

        [Fact]
        public void StyleValuesMustStartWithTheEndProperties()
        {
            using var c = new ClockedPanel { now = 0 };
            var box = new VisualElement();
            c.panel.visualTree.Add(box);
            var anim = box.experimental.animation.Start(new StyleValues { top = 1 }, new StyleValues { top = 2, left = 3 }, 10);
            Assert.Throws<ArgumentException>(() => c.Update());
            anim.Stop();
        }

        [Fact]
        public void EasingCurvesMatchTheirEquations()
        {
            Assert.Equal(0.75f, Easing.OutQuad(0.5f));
            Assert.Equal(0.125f, Easing.InOutQuad(0.25f));
            Assert.Equal(0.875f, Easing.OutCubic(0.5f), 5);
            Assert.Equal(0.765625f, Easing.OutBounce(0.5f), 5);
            Assert.Equal(1f, Easing.Step(0.5f));
            Assert.Equal(0f, Easing.Step(0.49f));
            Assert.Equal(0f, Easing.InElastic(0f));
            Assert.Equal(1f, Easing.OutElastic(1f));
            Assert.Equal(-0.0876975f, Easing.InBack(0.5f), 5);
        }

        /// <summary>Matches the Unity 6000.0.71f1 Editor (tests/projects/uitkanimclock):
        /// Panel.UpdateAnimations() ticks both ValueAnimation&lt;T&gt; and CSS transitions together.</summary>
        [Fact]
        public void PanelUpdateAnimationsTicksBothValueAnimationsAndCssTransitions()
        {
            using var c = new ClockedPanel { now = 1000 };
            var modal = new VisualElement();
            modal.style.width = 200;
            modal.style.height = 200;
            modal.style.display = DisplayStyle.None;
            c.panel.visualTree.Add(modal);

            var css = new VisualElement();
            css.style.width = 100;
            css.style.height = 100;
            css.style.opacity = 1f;
            css.style.transitionProperty = new List<StylePropertyName> { new StylePropertyName("opacity") };
            css.style.transitionDuration = new List<TimeValue> { new TimeValue(200, TimeUnit.Millisecond) };
            css.style.transitionTimingFunction = new List<EasingFunction> { EasingMode.Linear };
            c.panel.visualTree.Add(css);

            c.panel.ApplyStyles();
            c.panel.UpdateAnimations();

            modal.style.display = DisplayStyle.Flex;
            modal.transform.scale = new Vector3(0.1f, 0.1f, 0.1f);
            var anim = modal.experimental.animation.Scale(1f, 200).KeepAlive();
            css.style.opacity = 0f;
            c.panel.ApplyStyles();

            Assert.Equal(0.1f, modal.resolvedStyle.scale.value.x, 5);
            Assert.True(anim.isRunning);

            var expected = new (long t, float scale, bool running, float opacity)[]
            {
                (1000, 0.1f, true, 1f),
                (1033, 0.372498f, true, 0.835f),
                (1066, 0.595990f, true, 0.67f),
                (1100, 0.775f, true, 0.5f),
                (1133, 0.898998f, true, 0.335f),
                (1166, 0.973990f, true, 0.17f),
                (1200, 1f, false, 0f),
                (1233, 1f, false, 0f),
            };
            foreach (var step in expected)
            {
                c.now = step.t;
                c.panel.UpdateAnimations();
                Assert.Equal(step.scale, modal.resolvedStyle.scale.value.x, 4);
                Assert.Equal(step.running, anim.isRunning);
                Assert.Equal(step.opacity, css.resolvedStyle.opacity, 4);
            }
            anim.Recycle();
        }

        [Fact]
        public void ReentrantUpdateAnimationsDoesNotDoubleTickOrRecycleCrash()
        {
            using var c = new ClockedPanel { now = 1000 };
            var a = new VisualElement();
            var b = new VisualElement();
            c.panel.visualTree.Add(a);
            c.panel.visualTree.Add(b);

            int aTicks = 0, bTicks = 0, aCompleted = 0, bCompleted = 0;
            a.experimental.animation.Start(0f, 1f, 100, (e, v) =>
            {
                aTicks++;
                c.panel.UpdateAnimations(); // re-entrant during valueUpdated (including final tick with autoRecycle)
            }).OnCompleted(() =>
            {
                aCompleted++;
                c.panel.UpdateAnimations(); // re-entrant during onAnimationCompleted
            });
            b.experimental.animation.Start(0f, 1f, 100, (e, v) => bTicks++)
                .OnCompleted(() => bCompleted++);

            c.now = 1050;
            c.panel.UpdateAnimations();
            Assert.Equal(1, aTicks);
            Assert.Equal(1, bTicks);
            Assert.Equal(0, aCompleted);
            Assert.Equal(0, bCompleted);

            c.now = 1100;
            c.panel.UpdateAnimations();
            Assert.Equal(2, aTicks);
            Assert.Equal(2, bTicks);
            Assert.Equal(1, aCompleted);
            Assert.Equal(1, bCompleted);
        }

        [Fact]
        public void AnimationStartedFromCallbackTicksOnSameMillisecondUpdate()
        {
            using var c = new ClockedPanel { now = 1000 };
            var a = new VisualElement();
            var b = new VisualElement();
            c.panel.visualTree.Add(a);
            c.panel.visualTree.Add(b);

            var bValues = new List<float>();
            a.experimental.animation.Start(0f, 1f, 100, (e, v) => { })
                .OnCompleted(() => b.experimental.animation.Start(10f, 20f, 100, (e, v) => bValues.Add(v)));

            c.now = 1100;
            c.panel.UpdateAnimations(); // completes A and starts B at now=1100
            Assert.Empty(bValues);

            // Follow-up UpdateAnimations at the same millisecond must still tick newly started B.
            c.panel.UpdateAnimations();
            Assert.Equal(new[] { 10f }, bValues);
        }
    }

    [Collection("Frames")]
    public class UitkAnimationClockTests
    {
        static readonly PropertyInfo s_Clock = typeof(Panel).GetProperty("TimeSinceStartup", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);

        static void WithSavedClocks(Action body)
        {
            var saved = new Dictionary<FieldInfo, object>();
            foreach (var field in typeof(Time).GetFields(BindingFlags.Static | BindingFlags.NonPublic))
                if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive) saved[field] = field.GetValue(null);
            var savedClock = s_Clock.GetValue(null);
            int savedCapture = Time.captureFramerate;
            float savedScale = Time.timeScale;
            try { body(); }
            finally
            {
                s_Clock.SetValue(null, savedClock);
                Time.captureFramerate = savedCapture;
                Time.timeScale = savedScale;
                foreach (var pair in saved) pair.Key.SetValue(null, pair.Value);
            }
        }

        /// <summary>Matches the Unity 6000.0.71f1 Editor (tests/projects/uitkanimclock):
        /// Panel.TimeSinceStartup defaults to EditorApplication.timeSinceStartup * 1000 in Editor
        /// mode, null falls back to DefaultTimeSinceStartupMs (realtimeSinceStartup * 1000), and
        /// both clocks stay on wall time regardless of captureFramerate or timeScale.</summary>
        [Fact]
        public void PanelClockDefaultsToEditorClockFallsBackOnNullAndIgnoresCaptureAndTimeScale()
        {
            WithSavedClocks(() =>
            {
                // Advance the editor clock before entering Play mode so EditorApplication.timeSinceStartup
                // and Time.realtimeSinceStartup clearly diverge (control for the null fallback).
                System.Threading.Thread.Sleep(50);
                Time.s_FrameCount = 0;
                Time.s_Time = Time.s_UnscaledTime = 0;
                Time.PlayStarting();

                var initialDelegate = s_Clock.GetValue(null);
                Assert.NotNull(initialDelegate);

                long editorPanelMs = Panel.TimeSinceStartupMs();
                long editorClockMs = (long)(UnityEditor.EditorApplication.timeSinceStartup * 1000.0);
                Assert.InRange(Math.Abs(editorPanelMs - editorClockMs), 0, 10);

                // Setting TimeSinceStartup to null switches to DefaultTimeSinceStartupMs (realtimeSinceStartup).
                s_Clock.SetValue(null, null);
                long fallbackMs = Panel.TimeSinceStartupMs();
                long defaultMs = Panel.DefaultTimeSinceStartupMs();
                long realtimeMs = (long)(Time.realtimeSinceStartup * 1000f);
                Assert.InRange(Math.Abs(fallbackMs - defaultMs), 0, 5);
                Assert.InRange(Math.Abs(fallbackMs - realtimeMs), 0, 10);
                Assert.True(editorPanelMs - fallbackMs >= 30,
                    $"expected null fallback to switch from editor clock ({editorPanelMs}) to realtime ({fallbackMs})");

                // Restore default Editor clock and verify captureFramerate=30 + timeScale=0.5 do not
                // drive Panel.TimeSinceStartupMs() or ValueAnimation<T>.
                s_Clock.SetValue(null, initialDelegate);
                using var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
                var elem = new VisualElement();
                panel.visualTree.Add(elem);
                panel.ApplyStyles();

                Time.captureFramerate = 30;
                Time.timeScale = 1f;
                Time.BeginFrame(0, 0);
                double gameStart = Time.timeAsDouble;
                elem.transform.scale = new Vector3(0.1f, 0.1f, 0.1f);
                var anim = elem.experimental.animation.Scale(1f, 400).KeepAlive();
                for (int i = 0; i < 6; i++)
                {
                    Time.BeginFrame(0.001, 0);
                    panel.UpdateAnimations();
                }
                // Game time moved 200 ms (6 / 30 s) while wall time moved < 50 ms: animation stays early.
                Assert.True((Time.timeAsDouble - gameStart) * 1000.0 >= 195.0);
                Assert.True(anim.isRunning);
                Assert.True(elem.resolvedStyle.scale.value.x < 0.5f,
                    $"expected wall-clock scale to stay below 0.5, got {elem.resolvedStyle.scale.value.x}");
                anim.Recycle();

                // Control with timeScale=0.5 and 50 ms sleeps: wall time exceeds 200 ms while game time
                // stays below 170 ms, so the 200 ms Scale animation completes.
                Time.captureFramerate = 0;
                Time.timeScale = 0.5f;
                double tsGameStart = Time.timeAsDouble;
                elem.transform.scale = new Vector3(0.1f, 0.1f, 0.1f);
                var anim2 = elem.experimental.animation.Scale(1f, 200).KeepAlive();
                for (int i = 0; i < 5; i++)
                {
                    System.Threading.Thread.Sleep(50);
                    Time.BeginFrame(0.05, 0);
                    panel.UpdateAnimations();
                }
                Assert.True((Time.timeAsDouble - tsGameStart) * 1000.0 < 170.0);
                Assert.False(anim2.isRunning);
                Assert.Equal(1f, elem.resolvedStyle.scale.value.x, 4);
                anim2.Recycle();
            });
        }
    }
}
