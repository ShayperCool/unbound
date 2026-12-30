using System;
using System.Collections.Generic;
using UnityEditor.Animations;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class LifecycleSiblingBehaviour : StateMachineBehaviour
    {
        public int TouchCount;
        public void Touch() => TouchCount++;
    }

    public sealed class LifecycleProbeBehaviour : StateMachineBehaviour
    {
        public static List<string> Log = new List<string>();
        public static Action<Animator, string> OnEnterAction;
        public static Action<Animator, string> OnUpdateAction;
        public static Action<Animator, string> OnExitAction;

        public string Tag;
        public bool DereferenceSiblingOnExit;

        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Log.Add($"enter:{Tag}");
            OnEnterAction?.Invoke(animator, Tag);
        }

        public override void OnStateUpdate(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Log.Add($"update:{Tag}");
            OnUpdateAction?.Invoke(animator, Tag);
        }

        public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Log.Add($"exit:{Tag}");
            if (DereferenceSiblingOnExit)
            {
                // Mirrors real game scripts that assume Animator.GetBehaviour<T>() is non-null
                // inside OnStateExit (would throw NullReferenceException on an inactive/unbound Animator).
                animator.GetBehaviour<LifecycleSiblingBehaviour>().Touch();
            }
            OnExitAction?.Invoke(animator, Tag);
        }
    }

    public sealed class LifecycleMoveIkProbeBehaviour : StateMachineBehaviour
    {
        public static List<string> Log = new List<string>();
        public static Action<Animator, string> OnMoveAction;
        public static Action<Animator, string> OnIkAction;

        public string Tag;

        public override void OnStateMove(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Log.Add($"move:{Tag}");
            OnMoveAction?.Invoke(animator, Tag);
        }

        public override void OnStateIK(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Log.Add($"ik:{Tag}");
            OnIkAction?.Invoke(animator, Tag);
        }
    }

    public sealed class LifecycleEventReceiver : MonoBehaviour
    {
        public Action<GameObject> OnTrigger;
        void TriggerDeactivate() => OnTrigger?.Invoke(gameObject);
    }

    /// <summary>Regression tests for <see cref="AnimatorPlayer"/> <see cref="StateMachineBehaviour"/>
    /// callback lifecycle guards: ensures queued callbacks do not fire after an AnimationEvent or
    /// earlier callback deactivates, destroys, rebinds, or detaches the Animator, and that states
    /// replaced during a pre-first-tick <c>Update(0)</c> do not fire spurious <c>OnStateExit</c>,
    /// while preserving documented Unity guarantees on active hierarchies.</summary>
    [Collection("Animation")]
    public sealed class AnimatorStateCallbackLifecycleTests : IDisposable
    {
        readonly List<UnityEngine.Object> m_Made = new List<UnityEngine.Object>();
        readonly List<string> m_ErrorLogs = new List<string>();

        public AnimatorStateCallbackLifecycleTests()
        {
            LifecycleProbeBehaviour.Log = new List<string>();
            LifecycleProbeBehaviour.OnEnterAction = null;
            LifecycleProbeBehaviour.OnUpdateAction = null;
            LifecycleProbeBehaviour.OnExitAction = null;
            LifecycleMoveIkProbeBehaviour.Log = new List<string>();
            LifecycleMoveIkProbeBehaviour.OnMoveAction = null;
            LifecycleMoveIkProbeBehaviour.OnIkAction = null;
            Application.logMessageReceived += OnLog;
        }

        void OnLog(string message, string stackTrace, LogType type)
        {
            if (type == LogType.Exception || type == LogType.Error)
                m_ErrorLogs.Add($"{type}: {message}");
        }

        public void Dispose()
        {
            Application.logMessageReceived -= OnLog;
            LifecycleProbeBehaviour.OnEnterAction = null;
            LifecycleProbeBehaviour.OnUpdateAction = null;
            LifecycleProbeBehaviour.OnExitAction = null;
            LifecycleMoveIkProbeBehaviour.OnMoveAction = null;
            LifecycleMoveIkProbeBehaviour.OnIkAction = null;
            for (int i = 0; i < m_Made.Count; i++)
                if (m_Made[i] != null && !m_Made[i].m_Destroyed)
                    UnityEngine.Object.DestroyImmediate(m_Made[i]);
            Assert.Empty(m_ErrorLogs);
        }

        AnimationClip MakeClip(string name, float length, bool loop = false, AnimationEvent[] events = null)
        {
            var clip = new AnimationClip { name = name, wrapMode = loop ? WrapMode.Loop : WrapMode.Once };
            var curve = AnimationCurve.Linear(0f, 0f, length, 1f);
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", curve);
            if (events != null) clip.events = events;
            m_Made.Add(clip);
            return clip;
        }

        LifecycleProbeBehaviour MakeProbe(string tag, bool derefSiblingOnExit = false)
        {
            var b = ScriptableObject.CreateInstance<LifecycleProbeBehaviour>();
            b.Tag = tag;
            b.DereferenceSiblingOnExit = derefSiblingOnExit;
            m_Made.Add(b);
            return b;
        }

        (GameObject Go, Animator Animator, AnimatorController Controller, AnimatorState StateA, AnimatorState StateB)
            BuildTwoStateSetup(
                Action<AnimatorState, AnimatorState> configureStates,
                AnimationEvent[] clipAEvents = null,
                bool addExitTimeTransition = true)
        {
            var controller = new AnimatorController { name = "LifecycleTestCtrl" };
            controller.AddLayer("Base Layer");
            var sm = controller.layers[0].stateMachine;

            var stateA = sm.AddState("StateA");
            var stateB = sm.AddState("StateB");
            stateA.motion = MakeClip("ClipA", 0.5f, loop: false, events: clipAEvents);
            stateB.motion = MakeClip("ClipB", 0.5f, loop: true);
            sm.defaultState = stateA;

            var sibling = ScriptableObject.CreateInstance<LifecycleSiblingBehaviour>();
            m_Made.Add(sibling);
            stateA.Behaviours.Add(sibling);

            configureStates?.Invoke(stateA, stateB);

            if (addExitTimeTransition)
            {
                var tr = stateA.AddTransition(stateB);
                tr.hasExitTime = true;
                tr.exitTime = 0.8f;
                tr.duration = 0f;
            }

            m_Made.Add(controller);

            var go = new GameObject("LifecycleAnimGo");
            m_Made.Add(go);
            var anim = go.AddComponent<Animator>();
            anim.runtimeAnimatorController = controller;
            anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            return (go, anim, controller, stateA, stateB);
        }

        [Fact]
        public void AnimationEventDeactivatingGameObjectSuppressesQueuedOnStateExitAndPreventsGetBehaviourNre()
        {
            var ev = new AnimationEvent { time = 0.35f, functionName = "TriggerDeactivate" };
            var (go, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, stateB) =>
                {
                    stateA.Behaviours.Add(MakeProbe("A", derefSiblingOnExit: true));
                    stateB.Behaviours.Add(MakeProbe("B"));
                },
                clipAEvents: new[] { ev });

            var recv = go.AddComponent<LifecycleEventReceiver>();
            recv.OnTrigger = target => target.SetActive(false);

            // First tick enters StateA.
            anim.Update(0.1f);
            Assert.Contains("enter:A", LifecycleProbeBehaviour.Log);

            // Advance past both event (0.35s) and exit-time transition (0.40s -> StateB).
            // The AnimationEvent deactivates the GO (clearing m_Player); queued Exit(A) and Enter(B) must not fire.
            LifecycleProbeBehaviour.Log.Clear();
            anim.Update(0.45f);

            Assert.False(go.activeInHierarchy);
            Assert.DoesNotContain("exit:A", LifecycleProbeBehaviour.Log);
            Assert.DoesNotContain("enter:B", LifecycleProbeBehaviour.Log);
            Assert.Empty(m_ErrorLogs);
        }

        [Fact]
        public void EarlierStateCallbackDeactivatingGameObjectSuppressesSubsequentOnStateExitAndEnter()
        {
            var (go, anim, _, _, _) = BuildTwoStateSetup((stateA, stateB) =>
            {
                stateA.Behaviours.Add(MakeProbe("A1"));
                stateA.Behaviours.Add(MakeProbe("A2", derefSiblingOnExit: true));
                stateB.Behaviours.Add(MakeProbe("B"));
            });

            LifecycleProbeBehaviour.OnExitAction = (a, tag) =>
            {
                if (tag == "A1") a.gameObject.SetActive(false);
            };

            anim.Update(0.1f);
            LifecycleProbeBehaviour.Log.Clear();

            // Triggers exit-time transition A -> B: A1.OnStateExit deactivates GO; A2.OnStateExit and B.OnStateEnter must be skipped.
            anim.Update(0.45f);

            Assert.Equal(new[] { "exit:A1" }, LifecycleProbeBehaviour.Log);
            Assert.False(go.activeInHierarchy);
            Assert.Empty(m_ErrorLogs);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void DestroyingAnimatorOrGameObjectDuringCallbackSuppressesRemainingCallbacks(bool destroyWholeGameObject)
        {
            var (_, anim, _, _, _) = BuildTwoStateSetup((stateA, stateB) =>
            {
                stateA.Behaviours.Add(MakeProbe("A1"));
                stateA.Behaviours.Add(MakeProbe("A2", derefSiblingOnExit: true));
                stateB.Behaviours.Add(MakeProbe("B"));
            });

            LifecycleProbeBehaviour.OnExitAction = (a, tag) =>
            {
                if (tag == "A1")
                {
                    if (destroyWholeGameObject) UnityEngine.Object.DestroyImmediate(a.gameObject);
                    else UnityEngine.Object.DestroyImmediate(a);
                }
            };

            anim.Update(0.1f);
            LifecycleProbeBehaviour.Log.Clear();

            anim.Update(0.45f);

            Assert.Equal(new[] { "exit:A1" }, LifecycleProbeBehaviour.Log);
            Assert.Empty(m_ErrorLogs);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void RebindOrControllerClearDuringCallbackSuppressesStalePlayerCallbacks(bool clearController)
        {
            var (_, anim, _, _, _) = BuildTwoStateSetup((stateA, stateB) =>
            {
                stateA.Behaviours.Add(MakeProbe("A1"));
                stateA.Behaviours.Add(MakeProbe("A2", derefSiblingOnExit: true));
                stateB.Behaviours.Add(MakeProbe("B"));
            });

            LifecycleProbeBehaviour.OnExitAction = (a, tag) =>
            {
                if (tag == "A1")
                {
                    if (clearController) a.runtimeAnimatorController = null;
                    else a.Rebind();
                }
            };

            anim.Update(0.1f);
            LifecycleProbeBehaviour.Log.Clear();

            anim.Update(0.45f);

            Assert.Equal(new[] { "exit:A1" }, LifecycleProbeBehaviour.Log);
            Assert.Empty(m_ErrorLogs);
        }

        [Fact]
        public void PreFirstTickPlayAndZeroDeltaUpdateDoesNotFireSpuriousOnStateExit()
        {
            var (_, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, stateB) =>
                {
                    stateA.Behaviours.Add(MakeProbe("A"));
                    stateB.Behaviours.Add(MakeProbe("B"));
                },
                addExitTimeTransition: false);

            // Switch away from default StateA before any advancing evaluation (dt == 0).
            anim.Play("StateB", 0, 0f);
            anim.Update(0f);
            Assert.Empty(LifecycleProbeBehaviour.Log);

            // First advancing tick must enter StateB without firing a spurious Exit for un-entered StateA.
            anim.Update(0.05f);
            Assert.DoesNotContain("enter:A", LifecycleProbeBehaviour.Log);
            Assert.DoesNotContain("exit:A", LifecycleProbeBehaviour.Log);
            Assert.Contains("enter:B", LifecycleProbeBehaviour.Log);
        }

        [Fact]
        public void ActiveAnimatorNormalTransitionDeliversEnterUpdateExitAndGetBehaviourSucceeds()
        {
            // Positive control: active Animator delivers full Enter -> Update -> Exit -> Enter sequence
            // and GetBehaviour<T>() succeeds inside OnStateExit.
            var (_, anim, _, _, _) = BuildTwoStateSetup((stateA, stateB) =>
            {
                stateA.Behaviours.Add(MakeProbe("A", derefSiblingOnExit: true));
                stateB.Behaviours.Add(MakeProbe("B"));
            });

            anim.Update(0.1f);
            anim.Update(0.1f);
            anim.Update(0.35f);

            Assert.Equal(new[] { "enter:A", "update:A", "exit:A", "enter:B" }, LifecycleProbeBehaviour.Log);
            Assert.Equal(1, anim.GetBehaviour<LifecycleSiblingBehaviour>().TouchCount);
        }

        [Fact]
        public void DisabledAnimatorOnActiveHierarchyStillDeliversCallbacksOnManualUpdate()
        {
            // Documented Unity guarantee (6000.0): disabling the Animator component on an active GO
            // retains its controller state; manual Animator.Update(dt) still runs callbacks.
            var (_, anim, _, _, _) = BuildTwoStateSetup((stateA, stateB) =>
            {
                stateA.Behaviours.Add(MakeProbe("A", derefSiblingOnExit: true));
                stateB.Behaviours.Add(MakeProbe("B"));
            });

            anim.enabled = false;
            anim.Update(0.1f);
            anim.Update(0.45f);

            Assert.Equal(new[] { "enter:A", "exit:A", "enter:B" }, LifecycleProbeBehaviour.Log);
            Assert.Equal(1, anim.GetBehaviour<LifecycleSiblingBehaviour>().TouchCount);
        }

        [Fact]
        public void KeepAnimatorStateOnDisableSuppressesWhileInactiveAndResumesAfterReactivation()
        {
            var (go, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, stateB) =>
                {
                    stateA.Behaviours.Add(MakeProbe("A"));
                    stateB.Behaviours.Add(MakeProbe("B"));
                },
                addExitTimeTransition: false);
            anim.keepAnimatorStateOnDisable = true;

            anim.Update(0.1f);
            Assert.Equal(new[] { "enter:A" }, LifecycleProbeBehaviour.Log);

            // Deactivating during a callback suppresses remaining callbacks while inactive.
            LifecycleProbeBehaviour.OnUpdateAction = (a, tag) =>
            {
                if (tag == "A") a.gameObject.SetActive(false);
            };
            LifecycleProbeBehaviour.Log.Clear();
            anim.Update(0.05f);
            Assert.Equal(new[] { "update:A" }, LifecycleProbeBehaviour.Log);
            Assert.False(go.activeInHierarchy);

            // Reactivate: retained state resumes callbacks cleanly.
            LifecycleProbeBehaviour.OnUpdateAction = null;
            go.SetActive(true);
            LifecycleProbeBehaviour.Log.Clear();
            anim.Play("StateB", 0, 0f);
            anim.Update(0.05f);
            Assert.Equal(new[] { "exit:A", "enter:B" }, LifecycleProbeBehaviour.Log);
        }

        [Fact]
        public void KeepAnimatorStateOnDisableAnimationEventDeactivateOnEntryStillFiresUpdateAfterReactivation()
        {
            // AnimationEvent deactivates the GO on the very first tick where StateA enters
            // (EnteredThisUpdate == true, Fresh == true). Step flags must still be cleared so
            // after reactivation under keepAnimatorStateOnDisable = true, OnStateUpdate fires.
            var ev = new AnimationEvent { time = 0.05f, functionName = "TriggerDeactivate" };
            var (go, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, _) => stateA.Behaviours.Add(MakeProbe("A")),
                clipAEvents: new[] { ev },
                addExitTimeTransition: false);
            anim.keepAnimatorStateOnDisable = true;

            var recv = go.AddComponent<LifecycleEventReceiver>();
            bool triggered = false;
            recv.OnTrigger = target =>
            {
                if (!triggered)
                {
                    triggered = true;
                    target.SetActive(false);
                }
            };

            anim.Update(0.1f);
            Assert.True(triggered);
            Assert.False(go.activeInHierarchy);
            Assert.Empty(LifecycleProbeBehaviour.Log);

            // Reactivate and advance: StateA must receive OnStateUpdate (not be skipped by stale EnteredThisUpdate).
            go.SetActive(true);
            anim.Update(0.05f);
            Assert.Contains("update:A", LifecycleProbeBehaviour.Log);
        }

        [Theory]
        [InlineData("deactivate")]
        [InlineData("destroyAnimator")]
        [InlineData("destroyGo")]
        [InlineData("rebind")]
        public void OnStateMoveDeactivateDestroyOrRebindSuppressesSubsequentMovesAndPoseWrite(string mode)
        {
            var m1 = ScriptableObject.CreateInstance<LifecycleMoveIkProbeBehaviour>();
            m1.Tag = "M1";
            var m2 = ScriptableObject.CreateInstance<LifecycleMoveIkProbeBehaviour>();
            m2.Tag = "M2";
            m_Made.Add(m1);
            m_Made.Add(m2);

            var (go, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, _) =>
                {
                    stateA.Behaviours.Add(m1);
                    stateA.Behaviours.Add(m2);
                },
                addExitTimeTransition: false);

            LifecycleMoveIkProbeBehaviour.OnMoveAction = (a, tag) =>
            {
                if (tag != "M1") return;
                switch (mode)
                {
                    case "deactivate": a.gameObject.SetActive(false); break;
                    case "destroyAnimator": UnityEngine.Object.DestroyImmediate(a); break;
                    case "destroyGo": UnityEngine.Object.DestroyImmediate(a.gameObject); break;
                    case "rebind": a.Rebind(); break;
                }
            };

            // ClipA animates m_LocalPosition.x from 0 -> 1 over 0.5s.
            // On rebind, defaults reset localPosition.x back to 0 and WritePose must not overwrite it to 0.5.
            anim.Update(0.25f);

            Assert.Equal(new[] { "move:M1" }, LifecycleMoveIkProbeBehaviour.Log);
            Assert.Empty(m_ErrorLogs);
            if (mode == "rebind")
                Assert.InRange(go.transform.localPosition.x, -1e-4f, 1e-4f);
        }

        [Theory]
        [InlineData("deactivate")]
        [InlineData("destroyAnimator")]
        [InlineData("rebind")]
        public void OnStateIKDeactivateDestroyOrRebindSuppressesSubsequentIKCallbacks(string mode)
        {
            var k1 = ScriptableObject.CreateInstance<LifecycleMoveIkProbeBehaviour>();
            k1.Tag = "K1";
            var k2 = ScriptableObject.CreateInstance<LifecycleMoveIkProbeBehaviour>();
            k2.Tag = "K2";
            m_Made.Add(k1);
            m_Made.Add(k2);

            var (_, anim, _, _, _) = BuildTwoStateSetup(
                (stateA, _) =>
                {
                    stateA.Behaviours.Add(k1);
                    stateA.Behaviours.Add(k2);
                },
                addExitTimeTransition: false);

            anim.Update(0.1f);
            LifecycleMoveIkProbeBehaviour.Log.Clear();

            LifecycleMoveIkProbeBehaviour.OnIkAction = (a, tag) =>
            {
                if (tag != "K1") return;
                switch (mode)
                {
                    case "deactivate": a.gameObject.SetActive(false); break;
                    case "destroyAnimator": UnityEngine.Object.DestroyImmediate(a); break;
                    case "rebind": a.Rebind(); break;
                }
            };

            anim.m_Player.InvokeStateIK(anim, 0);

            Assert.Equal(new[] { "ik:K1" }, LifecycleMoveIkProbeBehaviour.Log);
            Assert.Empty(m_ErrorLogs);
        }
    }
}
