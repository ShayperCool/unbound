using System;
using System.Collections.Generic;
using UnityEditor.Animations;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Negative-speed Animator state playback, HasExitTime crossings, ExitOvershoot,
    /// StateMachineBehaviour.OnStateExit timing, and generic root motion, verified against
    /// Unity 6000.0.71f1 Editor captures.
    /// </summary>
    [Collection("Animation")]
    public sealed class AnimatorNegativeSpeedExitTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();
        readonly IDisposable m_ReleaseScope = TestRelease.Pin(TestRelease.Measured);

        public void Dispose()
        {
            for (int i = m_Created.Count - 1; i >= 0; i--)
                if (m_Created[i] != null) Object.DestroyImmediate(m_Created[i]);
            m_ReleaseScope.Dispose();
        }

        T Track<T>(T obj) where T : Object { m_Created.Add(obj); return obj; }

        [SharedBetweenAnimators]
        sealed class CallbackRecorder : StateMachineBehaviour
        {
            public readonly List<string> Log = new List<string>();
            public string Label;

            public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
                Log.Add($"ENTER:{Label}");

            public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
                Log.Add($"EXIT:{Label}");
        }

        sealed class EventRecorder : MonoBehaviour
        {
            public readonly List<string> Events = new List<string>();
            public void OnProbeEvent(string tag) => Events.Add(tag);
        }

        AnimationClip MakeLinearClip(string name, bool loop, bool withEvents = false, bool rootCurve = false)
        {
            var clip = Track(new AnimationClip { name = name, m_LoopTime = loop });
            clip.SetCurve(rootCurve ? "" : "Child", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            if (withEvents)
            {
                clip.AddEvent(new AnimationEvent { time = 0.25f, functionName = nameof(EventRecorder.OnProbeEvent), stringParameter = "E25" });
                clip.AddEvent(new AnimationEvent { time = 0.75f, functionName = nameof(EventRecorder.OnProbeEvent), stringParameter = "E75" });
            }
            return clip;
        }

        (Animator Animator, Transform Child, EventRecorder Events, CallbackRecorder SmbA, CallbackRecorder SmbB) BuildRig(
            AnimationClip clipA,
            AnimationClip clipB,
            float speedA,
            float exitTime,
            float transitionDuration = 0f,
            bool hasFixedDuration = true,
            string speedParam = null,
            float initialSpeedParam = 1f,
            string boolConditionParam = null,
            bool applyRootMotion = false)
        {
            var ctrl = Track(new AnimatorController { name = "NegSpeedCtrl" });
            ctrl.AddLayer("Base");
            if (speedParam != null)
                ctrl.AddParameter(new AnimatorControllerParameter { name = speedParam, type = AnimatorControllerParameterType.Float, defaultFloat = initialSpeedParam });
            if (boolConditionParam != null)
                ctrl.AddParameter(new AnimatorControllerParameter { name = boolConditionParam, type = AnimatorControllerParameterType.Bool, defaultBool = false });

            var sm = ctrl.layers[0].stateMachine;
            var stateA = sm.AddState("A");
            stateA.motion = clipA;
            stateA.speed = speedA;
            if (speedParam != null)
            {
                stateA.speedParameterActive = true;
                stateA.speedParameter = speedParam;
            }

            var smbA = Track(stateA.AddStateMachineBehaviour<CallbackRecorder>());
            smbA.Label = "A";

            var stateB = sm.AddState("B");
            stateB.motion = clipB;
            var smbB = Track(stateB.AddStateMachineBehaviour<CallbackRecorder>());
            smbB.Label = "B";

            var tr = stateA.AddTransition(stateB);
            tr.hasExitTime = true;
            tr.exitTime = exitTime;
            tr.duration = transitionDuration;
            tr.hasFixedDuration = hasFixedDuration;
            if (boolConditionParam != null)
                tr.AddCondition(AnimatorConditionMode.If, 0f, boolConditionParam);

            var root = Track(new GameObject("NegSpeedRig"));
            var child = new GameObject("Child");
            child.transform.SetParent(root.transform, false);
            var events = root.AddComponent<EventRecorder>();
            var anim = root.AddComponent<Animator>();
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            anim.applyRootMotion = applyRootMotion;
            anim.runtimeAnimatorController = ctrl;
            return (anim, child.transform, events, smbA, smbB);
        }

        [Theory]
        [InlineData(0.0f, 1.0f, 0.0f, true)]
        [InlineData(0.25f, 0.25f, 0.0f, true)]
        [InlineData(0.5f, 0.5f, 0.0f, true)]
        [InlineData(1.0f, 1.0f, 0.0f, true)]
        [InlineData(0.5f, 0.5f, 0.2f, true)]
        [InlineData(0.5f, 0.5f, 0.2f, false)]
        public void StaticNegativeSpeed_NonLooping_ReversesClipAndExitsAtExitTime(
            float exitTime, float expectedCrossing, float duration, bool hasFixedDuration)
        {
            var clipA = MakeLinearClip("NonLoopA", loop: false, withEvents: true);
            var clipB = MakeLinearClip("NonLoopB", loop: false);
            var (anim, child, events, smbA, smbB) = BuildRig(clipA, clipB, speedA: -1.5f, exitTime: exitTime,
                transitionDuration: duration, hasFixedDuration: hasFixedDuration);

            // Unity 6000.0.71f1: static m_Speed = -1.5 advances normalizedTime positively (+0.15 per 0.1s)
            // while reversing clip sampling (1 - nt) and firing events in reverse order (E75 before E25).
            anim.Update(0.1f);
            var info0 = anim.GetCurrentAnimatorStateInfo(0);
            Assert.True(info0.IsName("A"));
            Assert.Equal(-1.5f, info0.speed, 4);
            Assert.Equal(0.15f, info0.normalizedTime, 4);
            Assert.Equal(0.85f, child.localPosition.x, 4);
            Assert.Contains("ENTER:A", smbA.Log);

            // Step until crossing (step k has nt = 0.15 * (k + 1)).
            int crossingStep = (int)Math.Ceiling(expectedCrossing / 0.15 - 1e-6) - 1;
            for (int step = 1; step <= crossingStep; step++)
                anim.Update(0.1f);

            double ntAtCross = 0.15 * (crossingStep + 1);
            float expectedOvershoot = (float)((ntAtCross - expectedCrossing) / 1.5);

            if (duration == 0f)
            {
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
                Assert.Equal(expectedOvershoot, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
                Assert.Contains("EXIT:A", smbA.Log);
                Assert.Contains("ENTER:B", smbB.Log);
            }
            else
            {
                Assert.True(anim.IsInTransition(0));
                float expectedDuration = hasFixedDuration ? duration : duration * (1f / 1.5f);
                Assert.Equal(expectedOvershoot / expectedDuration, anim.GetAnimatorTransitionInfo(0).normalizedTime, 4);
                Assert.Equal(expectedOvershoot, anim.GetNextAnimatorStateInfo(0).normalizedTime, 4);
                Assert.Contains("ENTER:B", smbB.Log);
                Assert.DoesNotContain("EXIT:A", smbA.Log);

                // Complete the transition.
                anim.Update(0.2f);
                Assert.False(anim.IsInTransition(0));
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
                Assert.Contains("EXIT:A", smbA.Log);
            }

            if (expectedCrossing >= 1.0f)
                Assert.Equal(new[] { "E75", "E25" }, events.Events);
        }

        [Fact]
        public void StaticNegativeSpeed_Looping_ExitsOnFirstAndLaterCycles()
        {
            var clipA = MakeLinearClip("LoopA", loop: true, withEvents: true);
            var clipB = MakeLinearClip("LoopB", loop: true);
            var (anim, child, events, smbA, smbB) = BuildRig(clipA, clipB, speedA: -1.5f, exitTime: 0.5f,
                boolConditionParam: "Go");

            // Play past first cycle with Go=false: nt advances positively and clip wraps in reverse.
            for (int i = 0; i < 8; i++) anim.Update(0.1f); // nt = 1.20
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.Equal(1.20f, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.Equal(0.80f, child.localPosition.x, 4);
            Assert.Equal(new[] { "E75", "E25" }, events.Events);
            Assert.DoesNotContain("EXIT:A", smbA.Log);

            // Enable Go and advance across 1.50 (in float32, 10 * 0.15f = 1.49999988f < 1.5f,
            // so Unity 6000.0.71f1 crosses 1.50 on the 11th step at nt = 1.64999986f).
            anim.SetBool("Go", true);
            anim.Update(0.1f); // 1.35
            anim.Update(0.1f); // 1.49999988
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            anim.Update(0.1f); // 1.64999986 -> crosses 1.50 with overshoot = 0.15 / 1.5 = 0.1
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Equal(0.1f, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.Contains("EXIT:A", smbA.Log);
            Assert.Contains("ENTER:B", smbB.Log);
        }

        [Theory]
        [InlineData(0.0f, 1.0f, 7, 0.0f)]
        [InlineData(0.25f, 1.0f, 6, 0.25f)]
        [InlineData(0.5f, 1.0f, 4, 0.5f)]
        [InlineData(1.0f, 1.05f, 1, 1.0f)]
        [InlineData(1.5f, 2.5f, 7, 1.5f)]
        public void NegativeSpeedParameter_NonLooping_DecreasingTimeCrossesExitTimeAndFiresOnStateExit(
            float exitTime, float startNt, int expectedExitStep, float expectedCrossing)
        {
            var clipA = MakeLinearClip("ParamNonLoopA", loop: false);
            var clipB = MakeLinearClip("ParamNonLoopB", loop: false);
            var (anim, _, _, smbA, smbB) = BuildRig(clipA, clipB, speedA: 1f, exitTime: exitTime,
                speedParam: "Spd", initialSpeedParam: -1.5f);

            anim.Play("A", 0, startNt);
            anim.Update(0.1f); // entry frame holds startNt
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.Equal(startNt, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            smbA.Log.Clear();
            smbB.Log.Clear();

            for (int step = 1; step < expectedExitStep; step++)
            {
                anim.Update(0.1f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"), $"Unexpected early exit at step {step}");
            }

            anim.Update(0.1f); // crossing step
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Contains("EXIT:A", smbA.Log);
            Assert.Contains("ENTER:B", smbB.Log);

            // Unity 6000.0.71f1: decreasing exit overshoot is signed (to - crossing) * len / |speed| <= 0.
            float ntAtCross = startNt - 0.15f * expectedExitStep;
            float expectedOvershoot = (ntAtCross - expectedCrossing) / 1.5f;
            Assert.Equal(expectedOvershoot, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void NegativeSpeedParameter_WithDuration_PreservesNegativeOvershootAndClampsBlendWeight(bool hasFixedDuration)
        {
            var clipA = MakeLinearClip("DurParamA", loop: false);
            var clipB = MakeLinearClip("DurParamB", loop: false);
            var (anim, child, _, smbA, smbB) = BuildRig(clipA, clipB, speedA: 1f, exitTime: 0.5f,
                transitionDuration: 0.2f, hasFixedDuration: hasFixedDuration, speedParam: "Spd", initialSpeedParam: -1.5f);

            anim.Play("A", 0, 1.0f);
            anim.Update(0.2f); // holds at 1.0
            smbA.Log.Clear();
            smbB.Log.Clear();

            anim.Update(0.2f); // 1.0 -> 0.7
            Assert.False(anim.IsInTransition(0));
            Assert.Equal(0.7f, child.localPosition.x, 4);

            anim.Update(0.2f); // 0.7 -> 0.4, crosses 0.5 with overshoot = (0.4 - 0.5) / 1.5 = -1/15
            Assert.True(anim.IsInTransition(0));
            float expectedDuration = hasFixedDuration ? 0.2f : 0.2f * (1f / 1.5f);
            float expectedOvershoot = -0.1f / 1.5f;
            Assert.Equal(expectedOvershoot / expectedDuration, anim.GetAnimatorTransitionInfo(0).normalizedTime, 4);
            Assert.Equal(expectedOvershoot, anim.GetNextAnimatorStateInfo(0).normalizedTime, 4);
            // Blend weight clamps negative transition progress to 0 so A stays at full weight (x = 0.4).
            Assert.Equal(0.4f, child.localPosition.x, 4);
            Assert.Equal(1f, anim.GetCurrentAnimatorClipInfo(0)[0].weight, 4);
            Assert.Equal(0f, anim.GetNextAnimatorClipInfo(0)[0].weight, 4);
            Assert.Contains("ENTER:B", smbB.Log);
            Assert.DoesNotContain("EXIT:A", smbA.Log);

            // Next step (+0.2s) advances elapsed from -1/15 to +2/15.
            anim.Update(0.2f);
            if (hasFixedDuration)
            {
                Assert.True(anim.IsInTransition(0));
                Assert.Equal(2f / 3f, anim.GetAnimatorTransitionInfo(0).normalizedTime, 4);
                Assert.Equal(2f / 15f, anim.GetNextAnimatorStateInfo(0).normalizedTime, 4);
                // 0.1 * (1/3) + (2/15) * (2/3) = 0.1222222
                Assert.Equal(0.1f / 3f + (2f / 15f) * (2f / 3f), child.localPosition.x, 4);

                anim.Update(0.2f);
                Assert.False(anim.IsInTransition(0));
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
                Assert.Contains("EXIT:A", smbA.Log);
            }
            else
            {
                // Normalized duration = 0.2f / 1.5f; in float32, elapsed reaches 0.99999988 of duration
                // (still transitioning at step 3, matching Unity 6000.0.71f1) and completes on step 4.
                Assert.True(anim.IsInTransition(0));
                Assert.Equal(1f, anim.GetAnimatorTransitionInfo(0).normalizedTime, 4);
                Assert.Equal(2f / 15f, anim.GetNextAnimatorStateInfo(0).normalizedTime, 4);
                Assert.Equal(2f / 15f, child.localPosition.x, 4);

                anim.Update(0.2f);
                Assert.False(anim.IsInTransition(0));
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
                Assert.Equal(1f / 3f, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
                Assert.Contains("EXIT:A", smbA.Log);
            }
        }

        [Fact]
        public void NegativeSpeedParameter_LoopingNegativeRange_MatchesUnityTruncationRules()
        {
            // exitTime == 0 crosses every integer going down (-1.0 from 0 -> -1.05).
            var clipA0 = MakeLinearClip("NegLoop0A", loop: true);
            var clipB0 = MakeLinearClip("NegLoop0B", loop: true);
            var (anim0, _, _, smbA0, smbB0) = BuildRig(clipA0, clipB0, speedA: 1f, exitTime: 0f,
                speedParam: "Spd", initialSpeedParam: -1.5f);
            for (int i = 0; i < 6; i++) anim0.Update(0.1f); // -0.90
            Assert.True(anim0.GetCurrentAnimatorStateInfo(0).IsName("A"));
            anim0.Update(0.1f); // -1.05 crosses -1.0
            Assert.True(anim0.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Contains("EXIT:A", smbA0.Log);
            Assert.Contains("ENTER:B", smbB0.Log);
            Assert.Equal(-0.05f / 1.5f, anim0.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);

            // exitTime == 0.5 with small step (dt = 0.1) in negative range never satisfies to <= trunc(to) + 0.5 < from.
            var clipA5 = MakeLinearClip("NegLoop5A", loop: true);
            var clipB5 = MakeLinearClip("NegLoop5B", loop: true);
            var (anim5, _, _, smbA5, _) = BuildRig(clipA5, clipB5, speedA: 1f, exitTime: 0.5f,
                speedParam: "Spd", initialSpeedParam: -1.5f);
            for (int i = 0; i < 16; i++) anim5.Update(0.1f); // -2.40
            Assert.True(anim5.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.DoesNotContain("EXIT:A", smbA5.Log);

            // exitTime == 0.25 with large step (-1.70 -> -2.50) crosses trunc(-2.50) + 0.25 = -1.75 (Unity 6000.0.71f1).
            var clipA25 = MakeLinearClip("NegLoop25A", loop: true);
            var clipB25 = MakeLinearClip("NegLoop25B", loop: true);
            var (anim25, _, _, smbA25, _) = BuildRig(clipA25, clipB25, speedA: 1f, exitTime: 0.25f,
                speedParam: "Spd", initialSpeedParam: -1f);
            anim25.Play("A", 0, -0.1f);
            anim25.Update(0.8f); // holds at -0.1
            smbA25.Log.Clear();
            anim25.Update(0.8f); // -0.9
            Assert.True(anim25.GetCurrentAnimatorStateInfo(0).IsName("A"));
            anim25.Update(0.8f); // -1.7
            Assert.True(anim25.GetCurrentAnimatorStateInfo(0).IsName("A"));
            anim25.Update(0.8f); // -2.5 -> crosses -1.75 with overshoot = -0.75
            Assert.True(anim25.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Equal(-0.75f, anim25.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.Contains("EXIT:A", smbA25.Log);

            // exitTime == 1.0 landing exactly on 1.0 (1.25 -> 1.0) then stepping down (1.0 -> 0.75) does NOT trigger (Unity 6000.0.71f1).
            var clipA1 = MakeLinearClip("NegLoop1A", loop: true);
            var clipB1 = MakeLinearClip("NegLoop1B", loop: true);
            var (anim1, _, _, smbA1, _) = BuildRig(clipA1, clipB1, speedA: 1f, exitTime: 1f,
                speedParam: "Spd", initialSpeedParam: -1f);
            anim1.Play("A", 0, 1.25f);
            anim1.Update(0.25f); // holds at 1.25
            smbA1.Log.Clear();
            anim1.Update(0.25f); // 1.00
            anim1.Update(0.25f); // 0.75
            anim1.Update(0.25f); // 0.50
            anim1.Update(0.25f); // 0.25
            anim1.Update(0.25f); // 0.00
            anim1.Update(0.25f); // -0.25
            Assert.True(anim1.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.DoesNotContain("EXIT:A", smbA1.Log);
        }

        [Fact]
        public void BothStaticAndParameterNegative_PlaysClipForwardAndExits()
        {
            var clipA = MakeLinearClip("BothNegA", loop: false, withEvents: true);
            var clipB = MakeLinearClip("BothNegB", loop: false);
            var (anim, child, events, smbA, smbB) = BuildRig(clipA, clipB, speedA: -1f, exitTime: 0.5f,
                speedParam: "Spd", initialSpeedParam: -1.5f);

            anim.Play("A", 0, 1.0f);
            anim.Update(0.1f); // holds at nt=1.0 -> 1 - 1.0 = 0.0
            Assert.Equal(0f, child.localPosition.x, 4);
            smbA.Log.Clear();
            smbB.Log.Clear();

            anim.Update(0.1f); // nt = 0.85 -> x = 0.15
            Assert.Equal(0.15f, child.localPosition.x, 4);
            anim.Update(0.1f); // nt = 0.70 -> x = 0.30, crosses E25
            Assert.Equal(0.30f, child.localPosition.x, 4);
            Assert.Equal(new[] { "E25" }, events.Events);
            anim.Update(0.1f); // nt = 0.55 -> x = 0.45
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            anim.Update(0.1f); // nt = 0.40 -> crosses 0.5, exits A to B with overshoot = -0.1 / 1.5
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Equal(-0.1f / 1.5f, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.Contains("EXIT:A", smbA.Log);
            Assert.Contains("ENTER:B", smbB.Log);
        }

        [Fact]
        public void PositiveSpeed_Control_UnchangedForwardExitAndSampling()
        {
            var clipA = MakeLinearClip("PosA", loop: false, withEvents: true);
            var clipB = MakeLinearClip("PosB", loop: false);
            var (anim, child, events, smbA, smbB) = BuildRig(clipA, clipB, speedA: 1.5f, exitTime: 1.0f);

            anim.Update(0.1f); // nt = 0.15, x = 0.15
            Assert.Equal(0.15f, child.localPosition.x, 4);
            for (int i = 0; i < 5; i++) anim.Update(0.1f); // nt = 0.90
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.Equal(0.90f, child.localPosition.x, 4);
            Assert.Equal(new[] { "E25", "E75" }, events.Events);

            anim.Update(0.1f); // nt = 1.05 -> exits at 1.0 with overshoot = +0.05 / 1.5
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Equal(0.05f / 1.5f, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.Contains("EXIT:A", smbA.Log);
            Assert.Contains("ENTER:B", smbB.Log);
        }

        [Theory]
        [InlineData(0f, null, 0f, 0f)]
        [InlineData(0f, null, 0.5f, 0.5f)]
        [InlineData(1f, "Spd", 0f, 0f)]
        [InlineData(1f, "Spd", 0.5f, 0.5f)]
        [InlineData(-1.5f, "Spd", 0f, 0f)]
        public void ZeroSpeed_Control_NeverSpuriouslyExits(float speedA, string speedParam, float exitTime, float startNt)
        {
            var clipA = MakeLinearClip("ZeroA", loop: false);
            var clipB = MakeLinearClip("ZeroB", loop: false);
            var (anim, _, _, smbA, smbB) = BuildRig(clipA, clipB, speedA: speedA, exitTime: exitTime,
                speedParam: speedParam, initialSpeedParam: 0f);

            if (startNt > 0f)
            {
                anim.Play("A", 0, startNt);
                anim.Update(0.1f); // entry frame holds startNt
                smbA.Log.Clear();
                smbB.Log.Clear();
            }
            for (int i = 0; i < 10; i++) anim.Update(0.1f);

            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("A"));
            Assert.Equal(startNt, anim.GetCurrentAnimatorStateInfo(0).normalizedTime, 4);
            Assert.DoesNotContain("EXIT:A", smbA.Log);
            Assert.Empty(smbB.Log);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void StaticNegativeSpeed_GenericRootMotion_MovesBackwards(bool loop)
        {
            var clipA = MakeLinearClip("RootNegA", loop: loop, rootCurve: true);
            var clipB = MakeLinearClip("RootNegB", loop: loop, rootCurve: true);
            var (anim, _, _, _, _) = BuildRig(clipA, clipB, speedA: -1.5f, exitTime: 10f, applyRootMotion: true);

            for (int i = 0; i < 6; i++) anim.Update(0.1f); // nt = 0.90
            Assert.Equal(-0.90f, anim.transform.position.x, 4);

            anim.Update(0.1f); // nt = 1.05
            Assert.Equal(loop ? -1.05f : -1.0f, anim.transform.position.x, 4);

            anim.Update(0.1f); // nt = 1.20
            Assert.Equal(loop ? -1.20f : -1.0f, anim.transform.position.x, 4);
        }

        [Fact]
        public void NegativeSpeedParameter_ImmediateExit_FiresLeftEventsAtCrossingAndNoSpuriousNextEntryEvents()
        {
            var clipA = MakeLinearClip("EvtLeftA", loop: false, withEvents: true);
            var clipB = MakeLinearClip("EvtLeftB", loop: true);
            clipB.AddEvent(new AnimationEvent { time = 0.98f, functionName = nameof(EventRecorder.OnProbeEvent), stringParameter = "B98" });
            var (anim, _, events, smbA, smbB) = BuildRig(clipA, clipB, speedA: 1f, exitTime: 0.75f,
                speedParam: "Spd", initialSpeedParam: -1.5f);

            anim.Play("A", 0, 1.0f);
            anim.Update(0.1f); // holds at 1.0
            smbA.Log.Clear();
            smbB.Log.Clear();
            events.Events.Clear();

            anim.Update(0.1f); // 1.00 -> 0.85
            Assert.Empty(events.Events);
            anim.Update(0.1f); // 0.85 -> 0.70, crosses 0.75 (overshoot = -0.0333s -> B enters at -0.0333)
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("B"));
            Assert.Contains("EXIT:A", smbA.Log);
            Assert.Contains("ENTER:B", smbB.Log);
            // A crossed E75 at 0.75 on exit; B must NOT spuriously scan backwards 0.0 -> -0.0333 to fire B98.
            Assert.Equal(new[] { "E75" }, events.Events);
        }
    }
}
