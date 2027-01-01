using System;
using System.Collections.Generic;
using UnityEditor.Animations;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class ExitTimeProbeBehaviour : StateMachineBehaviour
    {
        public static List<(int Step, string Kind, string Tag, float NormalizedTime)> Log =
            new List<(int, string, string, float)>();
        public static int CurrentStep;

        public string Tag;

        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
            Log.Add((CurrentStep, "enter", Tag, stateInfo.normalizedTime));

        public override void OnStateUpdate(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
            Log.Add((CurrentStep, "update", Tag, stateInfo.normalizedTime));

        public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
            Log.Add((CurrentStep, "exit", Tag, stateInfo.normalizedTime));
    }

    /// <summary>
    /// Parity tests for Animator <c>HasExitTime</c> transitions after long incoming transitions,
    /// negative <c>exitTime</c> clamping, late conditions, offsets past <c>exitTime</c>, and
    /// <c>InterruptionSource</c>/<c>OrderedInterruption</c> priority queues.
    /// Verified against Unity 6000.0.71f1 Editor captures and the Unity 6000.0 Manual
    /// ("Animation transitions" -> Has Exit Time, Transition interruption, Ordered Interruption).
    /// </summary>
    [Collection("Animation")]
    public sealed class AnimatorExitTimeTransitionTests : IDisposable
    {
        readonly List<UnityEngine.Object> m_Created = new List<UnityEngine.Object>();

        public AnimatorExitTimeTransitionTests()
        {
            ExitTimeProbeBehaviour.Log = new List<(int, string, string, float)>();
            ExitTimeProbeBehaviour.CurrentStep = 0;
        }

        public void Dispose()
        {
            ExitTimeProbeBehaviour.Log = new List<(int, string, string, float)>();
            for (int i = 0; i < m_Created.Count; i++)
                if (m_Created[i] != null && !m_Created[i].m_Destroyed)
                    UnityEngine.Object.DestroyImmediate(m_Created[i]);
        }

        AnimationClip MakeClip(string name, float length, bool loop)
        {
            var clip = new AnimationClip { name = name };
            clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, length, 1f));
            clip.m_LoopTime = loop;
            clip.m_StopTime = length;
            m_Created.Add(clip);
            return clip;
        }

        Animator BuildChain(
            bool bLoop,
            float abDuration,
            float abOffset,
            TransitionInterruptionSource abInterrupt,
            bool abOrdered,
            float bLength,
            float bSpeed,
            float bcExitTime,
            float bcDuration,
            bool bcUseBool = false,
            bool abAnyState = false,
            bool startInB = false,
            bool addSecondAnyStateBefore = false,
            bool addSecondAnyStateAfter = false)
        {
            var ctrl = new AnimatorController { name = "ExitTimeChain" };
            ctrl.AddLayer("Base Layer");
            m_Created.Add(ctrl);
            if (bcUseBool) ctrl.AddParameter("go", AnimatorControllerParameterType.Bool);
            if (abAnyState) ctrl.AddParameter("enterB", AnimatorControllerParameterType.Trigger);
            if (addSecondAnyStateBefore || addSecondAnyStateAfter)
                ctrl.AddParameter("toD", AnimatorControllerParameterType.Trigger);

            var sm = ctrl.layers[0].stateMachine;
            var clipA = MakeClip("ClipA", 1.0f, true);
            var clipB = MakeClip("ClipB", bLength, bLoop);
            var clipC = MakeClip("ClipC", 1.0f, true);

            AnimatorState stateA = null;
            AnimatorState stateB;
            AnimatorState stateC;
            if (!startInB)
            {
                stateA = sm.AddState("StateA");
                stateA.motion = clipA;
                stateB = sm.AddState("StateB");
                stateB.motion = clipB;
                stateB.speed = bSpeed;
                stateC = sm.AddState("StateC");
                stateC.motion = clipC;
                var smbA = stateA.AddStateMachineBehaviour<ExitTimeProbeBehaviour>();
                smbA.Tag = "A";
            }
            else
            {
                stateB = sm.AddState("StateB");
                stateB.motion = clipB;
                stateB.speed = bSpeed;
                stateC = sm.AddState("StateC");
                stateC.motion = clipC;
            }

            var smbB = stateB.AddStateMachineBehaviour<ExitTimeProbeBehaviour>();
            smbB.Tag = "B";
            var smbC = stateC.AddStateMachineBehaviour<ExitTimeProbeBehaviour>();
            smbC.Tag = "C";

            AnimatorState stateD = null;
            if (addSecondAnyStateBefore || addSecondAnyStateAfter)
            {
                stateD = sm.AddState("StateD");
                stateD.motion = MakeClip("ClipD", 1.0f, true);
            }

            if (addSecondAnyStateBefore)
            {
                var tD = sm.AddAnyStateTransition(stateD);
                tD.hasExitTime = false;
                tD.hasFixedDuration = true;
                tD.duration = 0f;
                tD.AddCondition(AnimatorConditionMode.If, 0f, "toD");
            }

            if (!startInB)
            {
                AnimatorStateTransition tAB;
                if (abAnyState)
                {
                    tAB = sm.AddAnyStateTransition(stateB);
                    tAB.canTransitionToSelf = false;
                    tAB.hasExitTime = false;
                    tAB.AddCondition(AnimatorConditionMode.If, 0f, "enterB");
                }
                else
                {
                    tAB = stateA.AddTransition(stateB);
                    tAB.hasExitTime = true;
                    tAB.exitTime = 0.1f;
                }
                tAB.hasFixedDuration = true;
                tAB.duration = abDuration;
                tAB.offset = abOffset;
                tAB.interruptionSource = abInterrupt;
                tAB.orderedInterruption = abOrdered;
            }

            if (addSecondAnyStateAfter)
            {
                var tD = sm.AddAnyStateTransition(stateD);
                tD.hasExitTime = false;
                tD.hasFixedDuration = true;
                tD.duration = 0f;
                tD.AddCondition(AnimatorConditionMode.If, 0f, "toD");
            }

            if (!float.IsNaN(bcExitTime))
            {
                var tBC = stateB.AddTransition(stateC);
                tBC.hasExitTime = true;
                tBC.exitTime = bcExitTime;
                tBC.hasFixedDuration = true;
                tBC.duration = bcDuration;
                tBC.offset = 0f;
                if (bcUseBool)
                    tBC.AddCondition(AnimatorConditionMode.If, 0f, "go");
            }

            var go = new GameObject("ExitTimeRig");
            m_Created.Add(go);
            var anim = go.AddComponent<Animator>();
            anim.runtimeAnimatorController = ctrl;
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            return anim;
        }

        /// <summary>
        /// Unity 6000.0.71f1: whether StateB is non-looping or looping, normalizedTime keeps advancing
        /// past 1.0 during and after the incoming StateA -> StateB transition. When A -> B finishes at
        /// nt ~ 1.857 (already past exitTime = 0.6428573), B -> C does NOT fire immediately; it fires
        /// on the next recurring cycle crossing (2.6428573) with sub-frame overshoot and fires
        /// StateB.OnStateExit and StateC.OnStateEnter. Control: a short incoming blend (0.10s) fires
        /// on the first cycle (0.6428573).
        /// </summary>
        [Theory]
        [InlineData(false, 0f)]
        [InlineData(false, 0.1f)]
        [InlineData(true, 0f)]
        [InlineData(true, 0.1f)]
        public void PostTransitionExitTime_NonLoopingAndLooping_RecurOnNextCycleAndFireOnStateExit(bool bLoop, float bcDuration)
        {
            var anim = BuildChain(
                bLoop: bLoop,
                abDuration: 0.65f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 0.6428573f,
                bcDuration: bcDuration);

            ExitTimeProbeBehaviour.CurrentStep = 0;
            anim.Update(0f);

            int bBecameCurrentStep = -1;
            float bNtAtComplete = 0f;
            int bExitStep = -1;
            float bExitNt = 0f;
            int cEnterStep = -1;
            float cEnterNt = 0f;

            for (int s = 1; s <= 40; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                anim.Update(0.05f);
                var cur = anim.GetCurrentAnimatorStateInfo(0);
                if (bBecameCurrentStep < 0 && cur.IsName("StateB") && !anim.IsInTransition(0))
                {
                    bBecameCurrentStep = s;
                    bNtAtComplete = cur.normalizedTime;
                }
            }

            foreach (var entry in ExitTimeProbeBehaviour.Log)
            {
                if (entry.Tag == "B" && entry.Kind == "exit") { bExitStep = entry.Step; bExitNt = entry.NormalizedTime; }
                if (entry.Tag == "C" && entry.Kind == "enter") { cEnterStep = entry.Step; cEnterNt = entry.NormalizedTime; }
            }

            // Measured Unity 6000.0.71f1: A->B finishes at s15 with B.nt = 1.8571; B->C starts at s21 (crossing 2.6428573).
            Assert.Equal(15, bBecameCurrentStep);
            Assert.InRange(bNtAtComplete, 1.85f, 1.86f);
            Assert.Equal(21, cEnterStep);
            Assert.InRange(cEnterNt, 0.024f, 0.026f);
            if (bcDuration == 0f)
            {
                Assert.Equal(21, bExitStep);
                Assert.InRange(bExitNt, 2.71f, 2.72f);
            }
            else
            {
                Assert.Equal(23, bExitStep);
                Assert.InRange(bExitNt, 2.99f, 3.01f);
            }
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("StateC"));

            // Control: short incoming blend (0.10s) completes at s04 (nt = 0.2857 < 0.6428573) and exits on cycle 0 (s07).
            ExitTimeProbeBehaviour.Log.Clear();
            var control = BuildChain(
                bLoop: bLoop,
                abDuration: 0.10f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 0.6428573f,
                bcDuration: 0f);
            control.Update(0f);
            for (int s = 1; s <= 15; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                control.Update(0.05f);
            }
            var controlExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.Equal(7, controlExit.Step);
            Assert.InRange(controlExit.NormalizedTime, 0.71f, 0.72f);
        }

        /// <summary>
        /// Unity 6000.0.71f1: exitTime > 1.0 is one-shot (missed during a long incoming blend -> never
        /// fires; still ahead -> fires when crossed). exitTime == 1.0 and 0.0 recur at integer cycle
        /// boundaries. Behavior is identical for non-looping and looping clips.
        /// </summary>
        [Theory]
        [InlineData(false, 1.5f, false, -1)]
        [InlineData(true, 1.5f, false, -1)]
        [InlineData(false, 2.5f, true, 20)]
        [InlineData(true, 2.5f, true, 20)]
        [InlineData(false, 1.0f, true, 16)]
        [InlineData(true, 1.0f, true, 16)]
        [InlineData(false, 0.0f, true, 16)]
        [InlineData(true, 0.0f, true, 16)]
        public void PostTransitionExitTime_AboveOneIsOneShot_AtOneAndZeroRecur(
            bool bLoop, float exitTime, bool expectExit, int expectedStep)
        {
            var anim = BuildChain(
                bLoop: bLoop,
                abDuration: 0.65f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: exitTime,
                bcDuration: 0f);

            anim.Update(0f);
            for (int s = 1; s <= 40; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                anim.Update(0.05f);
            }

            var bExit = ExitTimeProbeBehaviour.Log.FindIndex(e => e.Tag == "B" && e.Kind == "exit");
            if (expectExit)
            {
                Assert.True(bExit >= 0, $"Expected StateB OnStateExit at step {expectedStep}");
                Assert.Equal(expectedStep, ExitTimeProbeBehaviour.Log[bExit].Step);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("StateC"));
            }
            else
            {
                Assert.Equal(-1, bExit);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("StateB"));
            }
        }

        /// <summary>
        /// Unity 6000.0.71f1: negative exitTime (e.g. -0.2) clamps to 0.0 and recurs at integer cycle
        /// boundaries (1.0, 2.0, ...), NOT at 0.8, 1.8, 2.8.
        /// </summary>
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void NegativeExitTime_ClampsToZeroAndRecursAtWholeCycles(bool bLoop)
        {
            // Short blend (0.1s), StateB length 1.0s, speed 1.0, exitTime = -0.2.
            // Unity 6000.0.71f1: stays in B past nt = 0.8 and exits at nt = 1.0 (step 11) with C.nt = 0.0.
            var shortBlend = BuildChain(
                bLoop: bLoop,
                abDuration: 0.10f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 1.0f,
                bSpeed: 1.0f,
                bcExitTime: -0.2f,
                bcDuration: 0f);
            shortBlend.Update(0f);
            for (int s = 1; s <= 12; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                shortBlend.Update(0.1f);
                if (s == 9)
                {
                    // nt = 0.8: must NOT have exited early at 0.8!
                    Assert.True(shortBlend.GetCurrentAnimatorStateInfo(0).IsName("StateB"));
                }
            }
            var shortExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            var shortEnter = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "C" && e.Kind == "enter");
            Assert.Equal(11, shortExit.Step);
            Assert.InRange(shortExit.NormalizedTime, 0.99f, 1.01f);
            Assert.InRange(shortEnter.NormalizedTime, -1e-4f, 1e-4f);

            // Long blend (0.65s), StateB eff = 0.35s (finishes at nt = 1.8571), exitTime = -0.2.
            // Unity 6000.0.71f1: exits at nt = 2.0 (step 16), NOT at 2.8.
            ExitTimeProbeBehaviour.Log.Clear();
            var longBlend = BuildChain(
                bLoop: bLoop,
                abDuration: 0.65f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: -0.2f,
                bcDuration: 0f);
            longBlend.Update(0f);
            for (int s = 1; s <= 25; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                longBlend.Update(0.05f);
            }
            var longExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.Equal(16, longExit.Step);
            Assert.InRange(longExit.NormalizedTime, 1.99f, 2.01f);
        }

        /// <summary>
        /// Unity 6000.0.71f1: when HasExitTime is combined with a bool condition that becomes true
        /// after exitTime was passed, exitTime <= 1.0 waits for the next recurring k + exitTime
        /// crossing, while exitTime > 1.0 never triggers (both non-looping and looping).
        /// </summary>
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void PostTransitionExitTime_WithBoolConditionLate_WaitsForNextCycleOrMissesOneShot(bool bLoop)
        {
            // Post-transition: bool set true at step 20 (nt = 2.5714) -> crosses 2.6428573 at step 21.
            var postTr = BuildChain(
                bLoop: bLoop,
                abDuration: 0.65f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 0.6428573f,
                bcDuration: 0f,
                bcUseBool: true);
            postTr.Update(0f);
            for (int s = 1; s <= 30; s++)
            {
                if (s == 20) postTr.SetBool("go", true);
                ExitTimeProbeBehaviour.CurrentStep = s;
                postTr.Update(0.05f);
            }
            var postExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.Equal(21, postExit.Step);

            // Start directly in B: exitTime = 0.6428573, bool set at step 6 (nt = 0.857 > 0.6428573) -> waits until 1.6428573 (step 12).
            ExitTimeProbeBehaviour.Log.Clear();
            var startB = BuildChain(
                bLoop: bLoop,
                abDuration: 0f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 0.6428573f,
                bcDuration: 0f,
                bcUseBool: true,
                startInB: true);
            startB.Update(0f);
            for (int s = 1; s <= 20; s++)
            {
                if (s == 6) startB.SetBool("go", true);
                ExitTimeProbeBehaviour.CurrentStep = s;
                startB.Update(0.05f);
                if (s == 6) Assert.True(startB.GetCurrentAnimatorStateInfo(0).IsName("StateB"));
            }
            var startBExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.Equal(12, startBExit.Step);

            // Start directly in B: exitTime = 1.5 (one-shot), bool set at step 12 (nt = 1.714 > 1.5) -> never exits.
            ExitTimeProbeBehaviour.Log.Clear();
            var oneShot = BuildChain(
                bLoop: bLoop,
                abDuration: 0f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 1.5f,
                bcDuration: 0f,
                bcUseBool: true,
                startInB: true);
            oneShot.Update(0f);
            for (int s = 1; s <= 25; s++)
            {
                if (s == 12) oneShot.SetBool("go", true);
                ExitTimeProbeBehaviour.CurrentStep = s;
                oneShot.Update(0.05f);
            }
            Assert.DoesNotContain(ExitTimeProbeBehaviour.Log, e => e.Tag == "B" && e.Kind == "exit");
            Assert.True(oneShot.GetCurrentAnimatorStateInfo(0).IsName("StateB"));
        }

        /// <summary>
        /// Unity 6000.0.71f1: entering StateB with m_TransitionOffset = 0.8 > exitTime = 0.5 (via
        /// short blend, instant transition, or Animator.Play) does not exit at 0.8; it waits until
        /// crossing 1.5 (both non-looping and looping).
        /// </summary>
        [Theory]
        [InlineData(false, 0.05f, 17)]
        [InlineData(true, 0.05f, 17)]
        [InlineData(false, 0f, 17)]
        [InlineData(true, 0f, 17)]
        public void TransitionOffsetGreaterThanExitTime_WaitsForNextCycle(bool bLoop, float abDuration, int expectedStep)
        {
            var anim = BuildChain(
                bLoop: bLoop,
                abDuration: abDuration,
                abOffset: 0.8f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 1.0f,
                bSpeed: 1.0f,
                bcExitTime: 0.5f,
                bcDuration: 0f);
            anim.Update(0f);
            for (int s = 1; s <= 25; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                anim.Update(0.05f);
            }
            var bExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.Equal(expectedStep, bExit.Step);
            Assert.InRange(bExit.NormalizedTime, 1.54f, 1.56f);

            // Control: Animator.Play("StateB", 0, 0.8f) from StateA also waits until crossing 1.5 instead of exiting at 0.8.
            ExitTimeProbeBehaviour.Log.Clear();
            var playAnim = BuildChain(
                bLoop: bLoop,
                abDuration: 0f,
                abOffset: 0f,
                abInterrupt: TransitionInterruptionSource.None,
                abOrdered: true,
                bLength: 1.0f,
                bSpeed: 1.0f,
                bcExitTime: 0.5f,
                bcDuration: 0f,
                startInB: false);
            playAnim.Update(0f);
            playAnim.Play("StateB", 0, 0.8f);
            for (int s = 1; s <= 25; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                playAnim.Update(0.05f);
            }
            var playExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.True(playAnim.GetCurrentAnimatorStateInfo(0).IsName("StateC"));
            Assert.InRange(playExit.NormalizedTime, 1.50f, 1.60f);
        }

        /// <summary>
        /// Unity 6000.0.71f1 &amp; 6000.0 Manual ("Transition interruption" -> Ordered Interruption):
        /// transitions are queued as [AnyState] -> [Source/Destination per InterruptionSource], and
        /// when OrderedInterruption is true, scanning stops at the active transition. Thus:
        /// - None: never interrupts mid-blend (exits post-transition at 2.6428573).
        /// - Destination / DestinationThenSource (state transition): interrupts mid-blend at 0.6428573.
        /// - SourceThenDestination (state transition): blocked by active when ordered=true, interrupts when ordered=false.
        /// - AnyState active transition: when ordered=true, active stops scanning before Destination/Source
        ///   and before lower-priority AnyState transitions; higher-priority AnyState transitions still interrupt,
        ///   and ordered=false allows both Destination and lower-priority AnyState interruptions.
        /// </summary>
        [Theory]
        [InlineData(TransitionInterruptionSource.None, true, false, false)]
        [InlineData(TransitionInterruptionSource.Destination, true, false, true)]
        [InlineData(TransitionInterruptionSource.Destination, false, false, true)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, true, false, true)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, false, false, true)]
        [InlineData(TransitionInterruptionSource.SourceThenDestination, true, false, false)]
        [InlineData(TransitionInterruptionSource.SourceThenDestination, false, false, true)]
        [InlineData(TransitionInterruptionSource.Destination, true, true, false)]
        [InlineData(TransitionInterruptionSource.Destination, false, true, true)]
        [InlineData(TransitionInterruptionSource.SourceThenDestination, true, true, false)]
        [InlineData(TransitionInterruptionSource.SourceThenDestination, false, true, true)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, true, true, false)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, false, true, true)]
        public void InterruptionSource_RespectsOrderedInterruptionForStateAndAnyStateTransitions(
            TransitionInterruptionSource source, bool ordered, bool abAnyState, bool expectMidBlendInterrupt)
        {
            var anim = BuildChain(
                bLoop: false,
                abDuration: 0.63479453f,
                abOffset: 0f,
                abInterrupt: source,
                abOrdered: ordered,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: 0.6428573f,
                bcDuration: 0f,
                abAnyState: abAnyState);

            anim.Update(0f);
            if (abAnyState) anim.SetTrigger("enterB");

            for (int s = 1; s <= 70; s++)
            {
                ExitTimeProbeBehaviour.CurrentStep = s;
                anim.Update(1f / 60f);
            }

            var bExit = ExitTimeProbeBehaviour.Log.Find(e => e.Tag == "B" && e.Kind == "exit");
            Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("StateC"));
            if (expectMidBlendInterrupt)
            {
                // Interrupted mid-blend on cycle 0 (crossing 0.6428573, nt < 1.0).
                Assert.InRange(bExit.NormalizedTime, 0.64f, 0.75f);
            }
            else
            {
                // Did NOT interrupt mid-blend; completed A->B at nt ~ 1.857 and exited on cycle 2 (crossing 2.6428573).
                Assert.InRange(bExit.NormalizedTime, 2.64f, 2.75f);
            }
        }

        /// <summary>
        /// Unity 6000.0.71f1: CrossFade and InterruptionSource.None cannot be interrupted even by
        /// AnyState transitions; any non-None InterruptionSource allows AnyState interruption, and
        /// when an AnyState transition is active, OrderedInterruption allows higher-priority AnyState
        /// transitions before it while blocking lower-priority AnyState transitions after it.
        /// </summary>
        [Theory]
        [InlineData(TransitionInterruptionSource.None, true, true, false)]
        [InlineData(TransitionInterruptionSource.None, true, false, false)]
        [InlineData(TransitionInterruptionSource.Source, true, true, true)]
        [InlineData(TransitionInterruptionSource.Source, false, true, false)]
        [InlineData(TransitionInterruptionSource.Source, false, false, true)]
        [InlineData(TransitionInterruptionSource.Destination, true, true, true)]
        [InlineData(TransitionInterruptionSource.Destination, false, true, false)]
        [InlineData(TransitionInterruptionSource.Destination, false, false, true)]
        public void AnyStateOrderedInterruption_RespectsInterruptionSourceAndPriorityOrder(
            TransitionInterruptionSource source, bool higherPriority, bool ordered, bool expectInterruptToD)
        {
            var anim = BuildChain(
                bLoop: false,
                abDuration: 0.63479453f,
                abOffset: 0f,
                abInterrupt: source,
                abOrdered: ordered,
                bLength: 0.70f,
                bSpeed: 2.0f,
                bcExitTime: float.NaN,
                bcDuration: 0f,
                abAnyState: true,
                addSecondAnyStateBefore: higherPriority,
                addSecondAnyStateAfter: !higherPriority);

            anim.Update(0f);
            anim.SetTrigger("enterB");
            anim.Update(1f / 60f);
            Assert.True(anim.IsInTransition(0));

            anim.SetTrigger("toD");
            anim.Update(1f / 60f);

            var cur = anim.GetCurrentAnimatorStateInfo(0);
            if (expectInterruptToD)
            {
                Assert.True(cur.IsName("StateD"));
            }
            else
            {
                Assert.False(cur.IsName("StateD"));
                Assert.True(anim.IsInTransition(0));
            }
        }

        /// <summary>
        /// Unity 6000.0.71f1: a state transition with InterruptionSource.None and a script-initiated
        /// CrossFade cannot be interrupted by an AnyState transition; changing InterruptionSource to
        /// Source allows the AnyState interruption (control).
        /// </summary>
        [Theory]
        [InlineData(TransitionInterruptionSource.None, false, false)]
        [InlineData(TransitionInterruptionSource.Source, false, true)]
        [InlineData(TransitionInterruptionSource.None, true, false)]
        public void StateTransitionNoneAndCrossFade_BlockAnyStateInterruption(
            TransitionInterruptionSource source, bool useCrossFade, bool expectInterruptToD)
        {
            var anim = BuildChain(
                bLoop: false,
                abDuration: 0.6f,
                abOffset: 0f,
                abInterrupt: source,
                abOrdered: true,
                bLength: 1.0f,
                bSpeed: 1.0f,
                bcExitTime: float.NaN,
                bcDuration: 0f,
                abAnyState: false,
                addSecondAnyStateBefore: true);

            anim.Update(0f);
            if (useCrossFade)
            {
                anim.CrossFadeInFixedTime("StateB", 0.6f);
                anim.Update(0.05f);
            }
            else
            {
                anim.Update(0.15f); // crosses A->B exitTime = 0.1 and enters A->B transition
            }
            Assert.True(anim.IsInTransition(0));

            anim.SetTrigger("toD");
            anim.Update(0.05f);

            var cur = anim.GetCurrentAnimatorStateInfo(0);
            if (expectInterruptToD)
            {
                Assert.True(cur.IsName("StateD"));
            }
            else
            {
                Assert.False(cur.IsName("StateD"));
                Assert.True(anim.IsInTransition(0));
            }
        }

        /// <summary>
        /// Unity 6000.0 Manual ("Transition interruption" -> Ordered Interruption): when multiple
        /// outgoing transitions live on the same source state, a higher-priority transition listed
        /// before the active transition still interrupts when OrderedInterruption is true, whereas a
        /// lower-priority transition listed after it is blocked when ordered=true and allowed when
        /// ordered=false (control). Covers Source and DestinationThenSource.
        /// </summary>
        [Theory]
        [InlineData(TransitionInterruptionSource.Source, true, true, true)]
        [InlineData(TransitionInterruptionSource.Source, false, true, false)]
        [InlineData(TransitionInterruptionSource.Source, false, false, true)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, true, true, true)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, false, true, false)]
        [InlineData(TransitionInterruptionSource.DestinationThenSource, false, false, true)]
        public void SourceStateOrderedInterruption_AllowsHigherPriorityAndBlocksLowerPriority(
            TransitionInterruptionSource source, bool higherPriority, bool ordered, bool expectInterruptToD)
        {
            var ctrl = new AnimatorController { name = "SourceOrderedChain" };
            ctrl.AddLayer("Base Layer");
            ctrl.AddParameter("toD", AnimatorControllerParameterType.Trigger);
            m_Created.Add(ctrl);

            var sm = ctrl.layers[0].stateMachine;
            var stateA = sm.AddState("StateA");
            stateA.motion = MakeClip("ClipA", 1.0f, true);
            var stateB = sm.AddState("StateB");
            stateB.motion = MakeClip("ClipB", 1.0f, true);
            var stateD = sm.AddState("StateD");
            stateD.motion = MakeClip("ClipD", 1.0f, true);

            if (higherPriority)
            {
                var tAD = stateA.AddTransition(stateD);
                tAD.hasExitTime = false;
                tAD.hasFixedDuration = true;
                tAD.duration = 0f;
                tAD.AddCondition(AnimatorConditionMode.If, 0f, "toD");
            }

            var tAB = stateA.AddTransition(stateB);
            tAB.hasExitTime = true;
            tAB.exitTime = 0.1f;
            tAB.hasFixedDuration = true;
            tAB.duration = 0.6f;
            tAB.interruptionSource = source;
            tAB.orderedInterruption = ordered;

            if (!higherPriority)
            {
                var tAD = stateA.AddTransition(stateD);
                tAD.hasExitTime = false;
                tAD.hasFixedDuration = true;
                tAD.duration = 0f;
                tAD.AddCondition(AnimatorConditionMode.If, 0f, "toD");
            }

            var go = new GameObject("SourceOrderedRig");
            m_Created.Add(go);
            var anim = go.AddComponent<Animator>();
            anim.runtimeAnimatorController = ctrl;
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;

            anim.Update(0f);
            anim.Update(0.15f); // enters A -> B transition
            Assert.True(anim.IsInTransition(0));

            anim.SetTrigger("toD");
            anim.Update(0.05f);

            var cur = anim.GetCurrentAnimatorStateInfo(0);
            if (expectInterruptToD)
            {
                Assert.True(cur.IsName("StateD"));
            }
            else
            {
                Assert.False(cur.IsName("StateD"));
                Assert.True(anim.IsInTransition(0));
            }
        }
    }
}
