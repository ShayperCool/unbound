using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using Unbound.Tests;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;
using Fixture = UnityEngine.Tests.HumanControllerGoalTests;

namespace UnityEngine.Tests
{
    /// <summary>
    /// An Animator Controller played through an AnimatorControllerPlayable poses and moves a
    /// humanoid Animator as the same controller on the Animator does (6000.0.71f1,
    /// tests/projects/humanoid controllerGraph.*: a controller as the source of the Animator's
    /// only output records the rows of the controller on the Animator itself; the Scripting API's
    /// AnimatorControllerPlayable page calls it a playable that controls a
    /// RuntimeAnimatorController and promises nothing about its pose). The Editor's values are in
    /// the probe; these tests keep the rule on another rig and other clips.
    /// </summary>
    [Collection("Animation")]
    public sealed class HumanControllerPlayableTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();
        readonly List<PlayableGraph> m_Graphs = new List<PlayableGraph>();
        readonly string m_Version = ProjectInfo.UnityVersion;

        public HumanControllerPlayableTests() => ProjectInfo.UnityVersion = "6000.0.71f1";

        public void Dispose()
        {
            foreach (var graph in m_Graphs)
                if (graph.IsValid()) graph.Destroy();
            foreach (var o in m_Created)
                if (o != null) Object.DestroyImmediate(o);
            ProjectInfo.UnityVersion = m_Version;
        }

        static readonly float[] s_Steps = { 0f, 0.25f, 0.2f };

        static (string, float)[] Moving((string, float)[] clip, string axis) =>
            clip.Select(c => c.Item1 == "RootT." + axis ? (c.Item1 + "+", c.Item2) : c).ToArray();

        /// <summary>A leaving for B after an exit time of 0.2 over 0.5 s, the clips moving along z and x.</summary>
        static string MovingTransition(bool footIK) =>
            Fixture.Header + Fixture.Layer("Base Layer", 1107000001, 0, 1f) + Fixture.Machine(1107000001, Fixture.StateA, Fixture.StateA, Fixture.StateB)
            + Fixture.State(Fixture.StateA, "A", Fixture.ClipA, footIK, 1101000001) + Fixture.State(Fixture.StateB, "B", Fixture.ClipB, false)
            + Fixture.Transition(1101000001, Fixture.StateB, 0.2f, 0.5f)
            + Fixture.Clip(Fixture.ClipA, "A", Moving(Fixture.s_A, "z")) + Fixture.Clip(Fixture.ClipB, "B", Moving(Fixture.s_B, "x"));

        static string Controller(string kind) => kind switch
        {
            "transition" => MovingTransition(false),
            "footIK" => MovingTransition(true),
            "tree" => Fixture.TreeController(false, null),
            "direct" => Fixture.TreeController(true, null, 0.3f, 0.4f),
            "override" => Fixture.LayerController(0, 0.5f),
            "additive" => Fixture.LayerController(1, 0.5f),
            _ => throw new ArgumentException(kind),
        };

        /// <summary>The controller on the Animator, stepped by <see cref="s_Steps"/>.</summary>
        Animator Own(string yaml, Action<RuntimeAnimatorController> edit = null)
        {
            var animator = Fixture.Rig(yaml, m_Created);
            edit?.Invoke(animator.runtimeAnimatorController);
            foreach (float step in s_Steps) animator.Update(step);
            return animator;
        }

        /// <summary>The controller as the source of the Animator's only output, evaluated by the
        /// same steps.</summary>
        Animator Played(string yaml, Action<Animator> before = null, Action<RuntimeAnimatorController> edit = null) =>
            Played(yaml, out _, out _, before, edit);

        Animator Played(string yaml, out PlayableGraph graph, out AnimatorControllerPlayable playable, Action<Animator> before = null,
            Action<RuntimeAnimatorController> edit = null)
        {
            var own = Fixture.Rig(yaml, m_Created);
            var controller = own.runtimeAnimatorController;
            own.runtimeAnimatorController = null;
            edit?.Invoke(controller);
            before?.Invoke(own);
            graph = PlayableGraph.Create("controller");
            m_Graphs.Add(graph);
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            playable = AnimatorControllerPlayable.Create(graph, controller);
            AnimationPlayableOutput.Create(graph, "animation", own).SetSourcePlayable(playable);
            foreach (float step in s_Steps) graph.Evaluate(step);
            return own;
        }

        /// <summary>The body and muscle curves the two poses hold. The goal curves are left out:
        /// an output's pose holds them relative to the body, a controller's own placed by it,
        /// and the bones show what both solve to.</summary>
        static void SameCurves(Animator expected, Animator actual)
        {
            for (int curve = HumanClipImport.RootFirst; curve < HumanClipImport.LeftHandFirst; curve++)
                if (curve < HumanClipImport.GoalFirst || curve >= HumanClipImport.MuscleFirst)
                    Near.Equal(expected.Human.Value(curve), actual.Human.Value(curve), 1e-6f);
        }

        static void SamePose(Animator expected, Animator actual)
        {
            SameCurves(expected, actual);
            var a = expected.GetComponentsInChildren<Transform>();
            var b = actual.GetComponentsInChildren<Transform>();
            Assert.Equal(a.Length, b.Length);
            for (int i = 0; i < a.Length; i++)
            {
                Assert.True((a[i].localPosition - b[i].localPosition).magnitude < 1e-5f, a[i].name);
                Assert.True(Quaternion.Angle(a[i].localRotation, b[i].localRotation) < 0.01f, a[i].name);
            }
            Assert.True((expected.deltaPosition - actual.deltaPosition).magnitude < 1e-6f);
            Assert.True(Quaternion.Angle(expected.deltaRotation, actual.deltaRotation) < 0.01f);
            Assert.True((expected.pivotPosition - actual.pivotPosition).magnitude < 1e-5f);
            Near.Equal(expected.pivotWeight, actual.pivotWeight, 1e-6f);
        }

        /// <summary>The playable's controller gives the pose, the root's step and the feet pivot
        /// of the Animator's own: in a transition (also with a state's Foot IK), a blend tree, a
        /// Direct blend tree below one and under an override and an additive layer.</summary>
        [Theory]
        [InlineData("transition")]
        [InlineData("footIK")]
        [InlineData("tree")]
        [InlineData("direct")]
        [InlineData("override")]
        [InlineData("additive")]
        public void AControllerPlayablePosesAndMovesAHumanoidAsItsOwnController(string kind)
        {
            string yaml = Controller(kind);
            var own = Own(yaml);
            var played = Played(yaml);
            SamePose(own, played);
        }

        /// <summary>A layer whose avatar mask leaves out Root does not place the body, played
        /// through the playable as on the Animator (6000.0.71f1, tests/projects/humanoid
        /// controllerGraph.maskOverrideNoRoot; the probe also has an additive layer and an
        /// upper body mask). Control: the mask changes the pose.</summary>
        [Theory]
        [InlineData(0, 1f)]
        [InlineData(0, 0.5f)]
        public void AControllerPlayablesMaskedLayerLeavesTheBodyAsItsOwnControllerDoes(int blending, float weight)
        {
            void NoRoot(RuntimeAnimatorController controller)
            {
                var mask = new AvatarMask();
                m_Created.Add(mask);
                mask.SetHumanoidBodyPartActive(AvatarMaskBodyPart.Root, false);
                controller.Graph.Layers[1].Mask = mask;
            }
            string yaml = Fixture.LayerController(blending, weight);
            var own = Own(yaml, NoRoot);
            var played = Played(yaml, edit: NoRoot);
            SamePose(own, played);
            var unmasked = Played(yaml);
            var a = played.GetComponentsInChildren<Transform>();
            var b = unmasked.GetComponentsInChildren<Transform>();
            Assert.Contains(Enumerable.Range(0, a.Length), i => (a[i].localPosition - b[i].localPosition).magnitude > 0.05f
                || Quaternion.Angle(a[i].localRotation, b[i].localRotation) > 1f);
        }

        /// <summary>A paused controller playable does not advance its states, and each evaluation
        /// steps the root over their last interval again (6000.0.71f1, tests/projects/humanoid
        /// controllerGraph.paused: paused for eight updates of one delta time, the Editor's root
        /// keeps moving, with the turn and the forward step of the update before the pause; the
        /// Scripting API says of PlayState.Paused only that the playable's local time does not
        /// advance; another delta time while paused is unmeasured). Control: playing again, the
        /// states go on.</summary>
        [Fact]
        public void APausedControllerPlayableRepeatsItsLastRootStep()
        {
            var played = Played(MovingTransition(false), out var graph, out var playable);
            float time = playable.GetCurrentAnimatorStateInfo(0).normalizedTime;
            playable.Pause();
            graph.Evaluate(0.2f);
            // The step of the states' last interval, over this update.
            var step = played.deltaPosition;
            Assert.True(step.magnitude > 0.05f, step.ToString());
            for (int i = 0; i < 3; i++)
            {
                var before = played.transform.position;
                graph.Evaluate(0.2f);
                Assert.Equal(time, playable.GetCurrentAnimatorStateInfo(0).normalizedTime);
                Assert.True((played.deltaPosition - step).magnitude < 1e-5f, played.deltaPosition.ToString());
                Assert.True((played.transform.position - before - step).magnitude < 1e-4f);
            }
            playable.Play();
            graph.Evaluate(0.2f);
            Assert.True(playable.GetCurrentAnimatorStateInfo(0).normalizedTime > time + 0.1f);
        }

        /// <summary>Controls of the comparison: the clips move the root and pose the muscles, a
        /// state's Foot IK changes the pose, and the root moves by the blend of the two clips'
        /// steps (both axes) while the transition runs.</summary>
        [Fact]
        public void TheComparedControllersMoveTheRootAndTheFeet()
        {
            var plain = Played(MovingTransition(false));
            Assert.True(plain.deltaPosition.z > 0.02f && plain.deltaPosition.x > 0.02f, plain.deltaPosition.ToString());
            Assert.True(plain.transform.position.magnitude > 0.1f);
            var footIK = Played(MovingTransition(true));
            var a = plain.GetComponentsInChildren<Transform>();
            var b = footIK.GetComponentsInChildren<Transform>();
            Assert.Contains(Enumerable.Range(0, a.Length), i => Quaternion.Angle(a[i].localRotation, b[i].localRotation) > 0.5f);
        }

        /// <summary>The playable asks for an IK pass when its controller's base layer does (the
        /// probe's controllers have one, their goals are read in it); layers above the first are
        /// unmeasured and get none. Control: without the setting there is no pass.</summary>
        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void AControllerPlayableAsksForItsBaseLayersIKPass(bool pass)
        {
            string yaml = MovingTransition(false);
            if (pass) yaml = yaml.Replace("m_IKPass: 0", "m_IKPass: 1");
            Assert.Equal(pass, yaml.Contains("m_IKPass: 1"));
            var played = Played(yaml);
            Assert.Equal(pass, played.Human.HasIKPass(0));
        }

        /// <summary>Without applyRootMotion the playable's controller poses the body and leaves
        /// the root where it is, as the Animator's own does.</summary>
        [Fact]
        public void AControllerPlayableLeavesTheRootWithoutRootMotion()
        {
            string yaml = MovingTransition(false);
            var played = Played(yaml, animator => animator.applyRootMotion = false);
            Assert.Equal(Vector3.zero, played.transform.position);
            Assert.Equal(Vector3.zero, played.deltaPosition);
            var own = Fixture.Rig(yaml, m_Created);
            own.applyRootMotion = false;
            foreach (float step in s_Steps) own.Update(step);
            SameCurves(own, played);
        }

        static AnimationClip GenericMovingClip(string name, float dxPerSec, float yawDegPerSec)
        {
            var clip = new AnimationClip { name = name };
            clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, dxPerSec));
            clip.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Transform), "localPosition.z", AnimationCurve.Constant(0f, 1f, 0f));
            var q0 = Quaternion.identity;
            var q1 = Quaternion.Euler(0f, yawDegPerSec, 0f);
            clip.SetCurve("", typeof(Transform), "localRotation.x", AnimationCurve.Linear(0f, q0.x, 1f, q1.x));
            clip.SetCurve("", typeof(Transform), "localRotation.y", AnimationCurve.Linear(0f, q0.y, 1f, q1.y));
            clip.SetCurve("", typeof(Transform), "localRotation.z", AnimationCurve.Linear(0f, q0.z, 1f, q1.z));
            clip.SetCurve("", typeof(Transform), "localRotation.w", AnimationCurve.Linear(0f, q0.w, 1f, q1.w));
            return clip;
        }

        string HumanAndGenericYaml(bool startWithHuman) =>
            Fixture.Header + Fixture.Layer("Base Layer", 1107000001, 0, 1f)
            + Fixture.Machine(1107000001, startWithHuman ? Fixture.StateA : Fixture.StateB, Fixture.StateA, Fixture.StateB)
            + Fixture.State(Fixture.StateA, "Human", Fixture.ClipA, false)
            + Fixture.State(Fixture.StateB, "Generic", Fixture.ClipB, false)
            + Fixture.Clip(Fixture.ClipA, "Human", Moving(Fixture.s_A, "z"))
            + Fixture.Clip(Fixture.ClipB, "Generic", Array.Empty<(string, float)>());

        RuntimeAnimatorController WithGenericClip(RuntimeAnimatorController controller, string clipName, AnimationClip replacement)
        {
            var overrides = new AnimatorOverrideController(controller);
            m_Created.Add(overrides);
            overrides[clipName] = replacement;
            return overrides;
        }

        /// <summary>A cross-fade between a humanoid state and a generic state blends both motions
        /// during the transition and hands over cleanly to generic motion on the completion step
        /// (6000.0.71f1, tests/projects/humanoid genericCut.fadeToGenericOn / fadeToHumanOn).</summary>
        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void HumanGenericCrossFadeBlendsBothMotionsAndCompletesCleanly(bool toGeneric)
        {
            var generic = GenericMovingClip("GenericMove", 2f, 30f);
            m_Created.Add(generic);
            var animator = Fixture.Rig(HumanAndGenericYaml(startWithHuman: toGeneric), m_Created);
            var controller = WithGenericClip(animator.runtimeAnimatorController, "Generic", generic);
            animator.runtimeAnimatorController = null;

            var graph = PlayableGraph.Create("human-generic-crossfade");
            m_Graphs.Add(graph);
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var playable = AnimatorControllerPlayable.Create(graph, controller);
            AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(playable);

            // Warm up in the starting state.
            graph.Evaluate(0f);
            graph.Evaluate(0.1f);
            // Cross-fade over 0.25 s (two 0.1 s steps mid-fade, third step completes the fade).
            playable.CrossFade(toGeneric ? "Generic" : "Human", 0.25f, 0, 0f);
            graph.Evaluate(0.1f);
            graph.Evaluate(0.1f);

            // Mid-transition: both the humanoid Z step and the generic X step + yaw contribute.
            Assert.True(animator.deltaPosition.x > 0.02f, $"expected generic X motion during fade, got {animator.deltaPosition}");
            Assert.True(animator.deltaPosition.z > 0.01f, $"expected humanoid Z motion during fade, got {animator.deltaPosition}");
            Assert.True(Quaternion.Angle(Quaternion.identity, animator.deltaRotation) > 0.2f,
                $"expected generic yaw contribution during fade, got {animator.deltaRotation}");

            // Complete the transition on the next 0.1 s step (layer.Completed is set on this update).
            graph.Evaluate(0.1f);
            if (toGeneric)
            {
                // Completion step into Generic must move by pure generic motion (not zero / stale pivot).
                Assert.True(animator.deltaPosition.x > 0.1f, $"expected generic X step on completion, got {animator.deltaPosition}");
                Assert.True(Quaternion.Angle(Quaternion.identity, animator.deltaRotation) > 1f,
                    $"expected generic yaw on completion, got {animator.deltaRotation}");
                Near.Equal(0.5f, animator.pivotWeight, 1e-6f);
                Assert.True((animator.pivotPosition - animator.rootPosition).magnitude < 1e-5f,
                    $"expected idle pivot at root on completion: pivot={animator.pivotPosition}, root={animator.rootPosition}");
            }
            else
            {
                Assert.True(animator.deltaPosition.z > 0.05f, $"expected humanoid Z step on completion, got {animator.deltaPosition}");
            }
        }

        /// <summary>On an unmeasured release family (6000.3), a humanoid/generic cross-fade retains
        /// the unmeasured fallback (humanoid motion alone) and emits the ignored diagnostic; on
        /// 6000.0 it blends both motions without logging it.</summary>
        [Fact]
        public void HumanGenericCrossFadeFallsBackAndReportsOnUnmeasuredRelease()
        {
            const string key = "AnimatorControllerPlayable root motion of a transition between humanoid and generic states";
            var generic = GenericMovingClip("GenericMove", 2f, 30f);
            m_Created.Add(generic);
            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Stubs.Forget(key);
            Debug.unityLogger.logHandler = new Fixture.CaptureHandler(prevHandler, logs);
            try
            {
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var animator = Fixture.Rig(HumanAndGenericYaml(startWithHuman: true), m_Created);
                    var controller = WithGenericClip(animator.runtimeAnimatorController, "Generic", generic);
                    animator.runtimeAnimatorController = null;

                    var graph = PlayableGraph.Create("unmeasured-crossfade");
                    m_Graphs.Add(graph);
                    graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                    var playable = AnimatorControllerPlayable.Create(graph, controller);
                    AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(playable);
                    graph.Evaluate(0f);
                    playable.CrossFade("Generic", 0.25f, 0, 0f);
                    graph.Evaluate(0.1f);
                    graph.Evaluate(0.1f);

                    Assert.Contains(logs, l => l.Contains(key, StringComparison.Ordinal));
                    Assert.True(MathF.Abs(animator.deltaPosition.x) < 1e-4f,
                        $"unmeasured family should not blend generic X step, got {animator.deltaPosition}");
                }

                logs.Clear();
                Stubs.Forget(key);
                var measuredAnimator = Fixture.Rig(HumanAndGenericYaml(startWithHuman: true), m_Created);
                var measuredController = WithGenericClip(measuredAnimator.runtimeAnimatorController, "Generic", generic);
                measuredAnimator.runtimeAnimatorController = null;
                var measuredGraph = PlayableGraph.Create("measured-crossfade");
                m_Graphs.Add(measuredGraph);
                measuredGraph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                var measuredPlayable = AnimatorControllerPlayable.Create(measuredGraph, measuredController);
                AnimationPlayableOutput.Create(measuredGraph, "animation", measuredAnimator).SetSourcePlayable(measuredPlayable);
                measuredGraph.Evaluate(0f);
                measuredPlayable.CrossFade("Generic", 0.25f, 0, 0f);
                measuredGraph.Evaluate(0.1f);
                measuredGraph.Evaluate(0.1f);
                Assert.DoesNotContain(logs, l => l.Contains(key, StringComparison.Ordinal));
                Assert.True(measuredAnimator.deltaPosition.x > 0.02f,
                    $"measured family should blend generic X step, got {measuredAnimator.deltaPosition}");
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget(key);
            }
        }

        /// <summary>An upper override layer playing a generic clip (with WriteDefaults enabled) over
        /// a moving humanoid base layer must not freeze the base layer's humanoid root motion or
        /// detach the body from the root.</summary>
        [Fact]
        public void UpperOverrideGenericLayerPreservesHumanoidBaseRootMotionAndBody()
        {
            var generic = new AnimationClip { name = "PropAnim" };
            generic.SetCurve("Prop", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            m_Created.Add(generic);

            var animator = Fixture.Rig(Fixture.LayerController(0, 1f, a: Moving(Fixture.s_A, "z")), m_Created);
            animator.runtimeAnimatorController.Graph.Layers[1].States[0].WriteDefaults = true;
            animator.runtimeAnimatorController = WithGenericClip(animator.runtimeAnimatorController, "B", generic);
            animator.Update(0f);
            animator.Update(0.1f);
            animator.Update(0.1f);

            // Humanoid base layer still advances along Z and body stays near the root (no unsubtracted drift).
            Assert.True(animator.deltaPosition.z > 0.05f, $"expected humanoid Z step, got {animator.deltaPosition}");
            Assert.True(MathF.Abs(animator.bodyPosition.z - animator.rootPosition.z) < 0.25f,
                $"expected body aligned with root, got body={animator.bodyPosition}, root={animator.rootPosition}");
        }

        /// <summary>Unmeasured humanoid/generic cross-fade shapes (WriteDefaults = false on the generic
        /// state, GameTime update mode, applyRootMotion = false, or an attached controller) do not
        /// silently enable generic blending, and unmeasured playable shapes still emit the warning.</summary>
        [Theory]
        [InlineData("writeDefaultsOff")]
        [InlineData("gameTime")]
        [InlineData("rootMotionOff")]
        [InlineData("attached")]
        public void UnmeasuredCrossFadeShapesKeepFallbackAndWarn(string mode)
        {
            const string key = "AnimatorControllerPlayable root motion of a transition between humanoid and generic states";
            var generic = GenericMovingClip("GenericMove", 2f, 30f);
            m_Created.Add(generic);
            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Stubs.Forget(key);
            Debug.unityLogger.logHandler = new Fixture.CaptureHandler(prevHandler, logs);
            try
            {
                var animator = Fixture.Rig(HumanAndGenericYaml(startWithHuman: true), m_Created);
                var baseController = animator.runtimeAnimatorController;
                var genericState = baseController.Graph.Layers[0].States.First(s => s.Name == "Generic");
                if (mode == "writeDefaultsOff") genericState.WriteDefaults = false;
                var controller = WithGenericClip(baseController, "Generic", generic);
                if (mode == "rootMotionOff") animator.applyRootMotion = false;

                if (mode == "attached")
                {
                    animator.runtimeAnimatorController = controller;
                    animator.Update(0f);
                    animator.CrossFade("Generic", 0.25f, 0, 0f);
                    animator.Update(0.1f);
                    animator.Update(0.1f);
                    Assert.True(MathF.Abs(animator.deltaPosition.x) < 1e-4f,
                        $"attached controller should not blend generic X step, got {animator.deltaPosition}");
                    return;
                }

                animator.runtimeAnimatorController = null;
                var graph = PlayableGraph.Create("unmeasured-shape-" + mode);
                m_Graphs.Add(graph);
                graph.SetTimeUpdateMode(mode == "gameTime" ? DirectorUpdateMode.GameTime : DirectorUpdateMode.Manual);
                var playable = AnimatorControllerPlayable.Create(graph, controller);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(playable);
                graph.Evaluate(0f);
                playable.CrossFade("Generic", 0.25f, 0, 0f);
                graph.Evaluate(0.1f);
                graph.Evaluate(0.1f);

                Assert.True(MathF.Abs(animator.deltaPosition.x) < 1e-4f,
                    $"{mode} should not blend generic X step, got {animator.deltaPosition}");
                if (mode != "rootMotionOff")
                    Assert.Contains(logs, l => l.Contains(key, StringComparison.Ordinal));
                else
                    Assert.DoesNotContain(logs, l => l.Contains(key, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget(key);
            }
        }

        /// <summary>Non-yaw generic root rotation or vertical generic translation in a measured
        /// cross-fade emits an unmeasured diagnostic so it is never silently approximated.</summary>
        [Fact]
        public void CrossFadeWarnsOnUnmeasuredPitchAndVerticalGenericMotion()
        {
            const string rotKey = "AnimatorControllerPlayable cross-fade with non-yaw generic root rotation";
            const string yKey = "AnimatorControllerPlayable cross-fade with vertical generic root translation";
            var generic = new AnimationClip { name = "GenericPitchAndY" };
            generic.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Constant(0f, 1f, 0f));
            generic.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            generic.SetCurve("", typeof(Transform), "localPosition.z", AnimationCurve.Constant(0f, 1f, 0f));
            var q0 = Quaternion.identity;
            var q1 = Quaternion.Euler(20f, 30f, 0f);
            generic.SetCurve("", typeof(Transform), "localRotation.x", AnimationCurve.Linear(0f, q0.x, 1f, q1.x));
            generic.SetCurve("", typeof(Transform), "localRotation.y", AnimationCurve.Linear(0f, q0.y, 1f, q1.y));
            generic.SetCurve("", typeof(Transform), "localRotation.z", AnimationCurve.Linear(0f, q0.z, 1f, q1.z));
            generic.SetCurve("", typeof(Transform), "localRotation.w", AnimationCurve.Linear(0f, q0.w, 1f, q1.w));
            m_Created.Add(generic);

            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Stubs.Forget(rotKey);
            Stubs.Forget(yKey);
            Debug.unityLogger.logHandler = new Fixture.CaptureHandler(prevHandler, logs);
            try
            {
                var animator = Fixture.Rig(HumanAndGenericYaml(startWithHuman: true), m_Created);
                var controller = WithGenericClip(animator.runtimeAnimatorController, "Generic", generic);
                animator.runtimeAnimatorController = null;

                var graph = PlayableGraph.Create("pitch-y-crossfade");
                m_Graphs.Add(graph);
                graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                var playable = AnimatorControllerPlayable.Create(graph, controller);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(playable);
                graph.Evaluate(0f);
                playable.CrossFade("Generic", 0.25f, 0, 0f);
                graph.Evaluate(0.1f);
                graph.Evaluate(0.1f);

                Assert.Contains(logs, l => l.Contains(rotKey, StringComparison.Ordinal));
                Assert.Contains(logs, l => l.Contains(yKey, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget(rotKey);
                Stubs.Forget(yKey);
            }
        }
    }
}
