using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using Unbound.Runtime.Playables;
using Unbound.Tests;
using UnityEditor.Animations;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Animation")]
    public class DirectHumanPlayableRootMotionTests
    {
        // A root-motion-only avatar isolates graph motion from retargeting. The offscreen
        // CullUpdateTransforms rig never requests a skeleton write or IK solve.
        static GameObject Rig(out Animator animator, out Avatar avatar)
        {
            var root = new GameObject("HumanMotion");
            avatar = Avatar.Create();
            avatar.SetConstant(new AvatarConstant
            {
                AvatarSkeleton = new Skeleton(1, 0),
                HumanSkeletonIndexArray = new[] { 0 },
                Human = new Human { Skeleton = new Skeleton(1, 0) },
            });
            animator = root.AddComponent<Animator>();
            animator.avatar = avatar;
            animator.applyRootMotion = true;
            animator.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
            return root;
        }

        static AnimationClip Clip(bool turn = true)
        {
            var clip = new AnimationClip();
            void Add(string attribute, float from, float to) => clip.m_Curves.Add(new ClipCurve
            {
                Binding = new CurveBinding { Path = "", Attribute = attribute, ClassId = 95 },
                Curve = AnimationCurve.Linear(0f, from, 1f, to),
            });
            Add("RootT.x", 0f, 2f);
            Add("RootT.y", 1f, 1f);
            Add("RootQ.x", 0f, 0f);
            Add("RootQ.y", 0f, turn ? 0.5f : 0f);
            Add("RootQ.z", 0f, 0f);
            Add("RootQ.w", 1f, turn ? 0.8660254f : 1f);
            clip.m_Version++;
            return clip;
        }

        static PlayableGraph Graph(Animator animator, AnimationClip clip, out AnimationClipPlayable playable)
        {
            var graph = PlayableGraph.Create("human-motion");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            playable = AnimationClipPlayable.Create(graph, clip);
            playable.SetApplyFootIK(false);
            AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(playable);
            return graph;
        }

        [Theory]
        [InlineData(TestRelease.Measured, DirectorUpdateMode.Manual)]
        [InlineData(TestRelease.Unmeasured, DirectorUpdateMode.Manual)]
        [InlineData("6000.4.2f1", DirectorUpdateMode.Manual)]
        [InlineData(TestRelease.Measured, DirectorUpdateMode.GameTime)]
        [InlineData(TestRelease.Unmeasured, DirectorUpdateMode.GameTime)]
        [InlineData("6000.4.2f1", DirectorUpdateMode.GameTime)]
        public void ADirectMirroredClipAppliesRootMotionAcrossReleases(
            string release, DirectorUpdateMode updateMode)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;

            var root = Rig(out var animator, out var avatar);
            var clip = Clip(turn: false);
            clip.m_Mirror = true;
            var graph = Graph(animator, clip, out _);
            graph.SetTimeUpdateMode(updateMode);
            try
            {
                int before = Hits();
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                Near.Equal(new Vector3(-.5f, 0f, 0f), root.transform.position, 1e-5f);
                Assert.Equal(before, Hits());

                // Control: disabling applyRootMotion without OnAnimatorMove suppresses root translation.
                animator.applyRootMotion = false;
                var beforeOff = root.transform.position;
                graph.Evaluate(0.25f);
                Near.Equal(beforeOff, root.transform.position, 1e-5f);
                Near.Equal(Vector3.zero, animator.deltaPosition, 1e-5f);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }

        [Theory]
        [InlineData(TestRelease.Measured, "generic", true, true)]
        [InlineData(TestRelease.Measured, "inactiveHuman", true, true)]
        [InlineData(TestRelease.Measured, "zeroAdditive", true, true)]
        [InlineData(TestRelease.Measured, "activeAdditive", true, true)]
        [InlineData(TestRelease.Measured, "generic", false, true)]
        [InlineData(TestRelease.Unmeasured, "generic", true, false)]
        public void ADirectControllerPlayableUsesTheContributingGenericBase(
            string release, string shape, bool rootMotion, bool measured)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;

            var root = Rig(out var animator, out var avatar);
            root.transform.position = new Vector3(3f, 0f, 0f);
            animator.applyRootMotion = rootMotion;
            var clip = new AnimationClip();
            clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            var humanClip = Clip(turn: false);
            var controller = new AnimatorController();
            controller.AddLayer("Base");
            var machine = controller.layers[0].stateMachine;
            machine.defaultState = machine.AddState("Generic");
            machine.defaultState.motion = clip;
            if (shape == "inactiveHuman") machine.AddState("Humanoid").motion = humanClip;
            if (shape.EndsWith("Additive", StringComparison.Ordinal))
            {
                controller.AddLayer("Additive");
                var layers = controller.layers;
                layers[1].blendingMode = AnimatorLayerBlendingMode.Additive;
                layers[1].defaultWeight = shape == "activeAdditive" ? .65f : 0f;
                var additive = layers[1].stateMachine;
                additive.defaultState = additive.AddState("Humanoid");
                additive.defaultState.motion = humanClip;
                controller.layers = layers;
            }

            var graph = PlayableGraph.Create();
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var playable = AnimatorControllerPlayable.Create(graph, controller);
            AnimationPlayableOutput.Create(graph, "out", animator).SetSourcePlayable(playable);
            try
            {
                int before = Hits();
                graph.Evaluate(0f);
                graph.Evaluate(.25f);
                bool moves = measured && rootMotion;
                Near.Equal(new Vector3(moves ? 3.5f : .5f, 0f, 0f), root.transform.position, 1e-5f);
                Near.Equal(new Vector3(moves ? .5f : 0f, 0f, 0f), animator.deltaPosition, 1e-5f);
                if (measured) Near.Equal(root.transform.position, animator.rootPosition, 1e-5f);
                Assert.Equal(!measured, Hits() > before);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(controller);
                Object.DestroyImmediate(humanClip);
                Object.DestroyImmediate(clip);
            }
        }

        [Theory]
        [InlineData(TestRelease.Measured, "attached", true)]
        [InlineData(TestRelease.Measured, "direct", true)]
        [InlineData(TestRelease.Unmeasured, "attached", false)]
        [InlineData(TestRelease.Measured, "mixer", false)]
        [InlineData(TestRelease.Measured, "job", false)]
        public void AnAdditiveLayerPosesTheBodyAboveAMeasuredEmptyBase(
            string release, string output, bool movesBody)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator additive humanoid body over no humanoid clip";
            const string streamDiagnostic = "AnimationHumanStream without humanoid body motion";
            int Hits(string key) => Stubs.HitReport().FirstOrDefault(hit => hit.Key == key).Value;

            var root = AnimationHumanStreamTests.Humanoid(out var animator);
            var avatar = animator.avatar;
            var hips = animator.GetBoneTransform(HumanBodyBones.Hips);
            var clip = Clip(turn: false);
            clip.SetCurve("", typeof(Animator), "Left Arm Down-Up", AnimationCurve.Constant(0f, 1f, .15f));
            var controller = new AnimatorController();
            controller.AddLayer("Base");
            controller.AddLayer("Additive");
            var layers = controller.layers;
            layers[0].stateMachine.defaultState = layers[0].stateMachine.AddState("Empty");
            var motionState = layers[1].stateMachine.AddState("Motion");
            motionState.motion = clip;
            layers[1].stateMachine.defaultState = motionState;
            layers[1].defaultWeight = .65f;
            layers[1].blendingMode = AnimatorLayerBlendingMode.Additive;
            controller.layers = layers;
            animator.applyRootMotion = true;
            PlayableGraph graph = default;
            Action<float> evaluate = animator.Update;
            try
            {
                if (output == "attached")
                {
                    animator.runtimeAnimatorController = controller;
                    animator.SetLayerWeight(1, .65f);
                }
                else if (output == "job")
                {
                    graph = AnimationHumanStreamTests.Graph(animator, (stream, frame) =>
                    {
                        _ = stream.AsHuman().bodyLocalPosition;
                    });
                    var job = graph.GetOutput(0).GetSourcePlayable();
                    job.SetInputCount(1);
                    var playable = AnimatorControllerPlayable.Create(graph, controller);
                    playable.SetLayerWeight(1, .65f);
                    Assert.True(graph.Connect(playable, 0, job, 0));
                    job.SetInputWeight(0, 1f);
                    evaluate = graph.Evaluate;
                }
                else
                {
                    graph = PlayableGraph.Create();
                    graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                    var playable = AnimatorControllerPlayable.Create(graph, controller);
                    playable.SetLayerWeight(1, .65f);
                    Playable source = playable;
                    if (output == "mixer")
                    {
                        var mixer = AnimationMixerPlayable.Create(graph, 1);
                        Assert.True(graph.Connect(playable, 0, mixer, 0));
                        mixer.SetInputWeight(0, 1f);
                        source = mixer;
                    }
                    AnimationPlayableOutput.Create(graph, "out", animator).SetSourcePlayable(source);
                    evaluate = graph.Evaluate;
                }

                int before = Hits(diagnostic), beforeStream = Hits(streamDiagnostic);
                evaluate(0f);
                var bodyInitial = hips.position;
                var rootInitial = root.transform.position;
                evaluate(.25f);
                Assert.Equal(movesBody, (hips.position - bodyInitial).magnitude > .05f);
                Near.Equal(rootInitial, root.transform.position, 1e-5f);
                Assert.Equal(!movesBody, Hits(diagnostic) > before);
                Assert.Equal(output == "job", Hits(streamDiagnostic) > beforeStream);
            }
            finally
            {
                if (graph.IsValid()) graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(controller);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void PausedClipDoesNotRepeatItsLastMotionInterval()
        {
            var root = Rig(out var animator, out var avatar);
            var clip = Clip();
            var graph = Graph(animator, clip, out var playable);
            var logger = Debug.unityLogger;
            var previous = logger.logHandler;
            var logs = new Logs();
            logger.logHandler = logs;
            try
            {
                Assert.True(animator.isHuman);
                Assert.True(clip.HasHumanCurves);
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                Assert.Equal(0.25, playable.GetTime());
                Assert.True(animator.deltaPosition.magnitude > 0.1f, string.Join("\n", logs.Messages));
                Assert.True(Quaternion.Angle(Quaternion.identity, animator.deltaRotation) > 1f);
                var position = root.transform.position;
                var rotation = root.transform.rotation;
                double time = playable.GetTime();
                playable.Pause();
                for (int i = 0; i < 3; i++)
                {
                    graph.Evaluate(0.25f);
                    Assert.Equal(time, playable.GetTime());
                    Near.Equal(position, root.transform.position, 1e-5f);
                    Near.SameRotation(rotation, root.transform.rotation, 1e-3f);
                    Near.Equal(Vector3.zero, animator.deltaPosition, 1e-5f);
                    Near.SameRotation(Quaternion.identity, animator.deltaRotation, 1e-3f);
                }
            }
            finally
            {
                logger.logHandler = previous;
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }

        /// <summary>A clip's root motion at a long time reads the time rounded up to a single
        /// (ClipSampling.ClipNormalized, tests/projects/humanoid longClipA/B): a step from 70000.3 s
        /// to 70000.3333 s moves as one from 0.3046875 s to 0.3359375 s, the singles above, not as
        /// one from the nearest singles (0.296875 s to 0.3359375 s).</summary>
        [Fact]
        public void LongTimesStepBetweenTheRoundedUpTimes()
        {
            Vector3 Step(double start, float dt)
            {
                var root = Rig(out var animator, out var avatar);
                var clip = Clip(turn: false);
                clip.m_LoopTime = true;
                clip.m_Version++;
                var graph = Graph(animator, clip, out var playable);
                try
                {
                    playable.SetTime(start);
                    graph.Evaluate(0f);
                    graph.Evaluate(dt);
                    return animator.deltaPosition;
                }
                finally
                {
                    graph.Destroy();
                    Object.DestroyImmediate(root);
                    Object.DestroyImmediate(avatar);
                    Object.DestroyImmediate(clip);
                }
            }
            var far = Step(70000.3, 1f / 30f);
            Near.Equal(Step(0.3046875, 0.03125f), far, 1e-5f);
            Assert.True((Step(0.296875, 0.0390625f) - far).magnitude > 1e-3f);
        }

        [Theory]
        [InlineData(0f)]
        [InlineData(0.25f)]
        [InlineData(1f)]
        public void FixedTwoInputMixerDeliversTranslationAndRotation(float weight)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var root = Rig(out var animator, out var avatar);
            var clip = Clip();
            var graph = PlayableGraph.Create("human-mixer");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var first = AnimationClipPlayable.Create(graph, clip);
                var second = AnimationClipPlayable.Create(graph, clip);
                first.SetApplyFootIK(false);
                second.SetApplyFootIK(false);
                var mixer = AnimationMixerPlayable.Create(graph, 2);
                mixer.ConnectInput(0, first, 0, weight);
                mixer.ConnectInput(1, second, 0, 1f - weight);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(mixer);
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                Assert.True(animator.deltaPosition.magnitude > 0.1f);
                Assert.True(Quaternion.Angle(Quaternion.identity, animator.deltaRotation) > 1f);
                Near.Equal(animator.deltaPosition, root.transform.position, 1e-5f);
                Near.SameRotation(animator.deltaRotation, root.transform.rotation, 1e-3f);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
                ProjectInfo.UnityVersion = version;
            }
        }

        /// <summary>The source of a humanoid mixer shape over copies of one clip, so a supported
        /// shape must move exactly as the direct clip does.</summary>
        static Playable HumanShape(PlayableGraph graph, AnimationClip clip, string shape, out AnimationMixerPlayable top)
        {
            AnimationClipPlayable Input()
            {
                var p = AnimationClipPlayable.Create(graph, clip);
                p.SetApplyFootIK(shape == "footIK");
                return p;
            }
            if (shape == "nested")
            {
                var inner = AnimationMixerPlayable.Create(graph, 2);
                inner.ConnectInput(0, Input(), 0, 0.5f);
                inner.ConnectInput(1, Input(), 0, 0.5f);
                top = AnimationMixerPlayable.Create(graph, 2);
                top.ConnectInput(0, Input(), 0, 0.4f);
                top.ConnectInput(1, inner, 0, 0.6f);
                return top;
            }
            if (shape == "one" || shape == "half")
            {
                top = AnimationMixerPlayable.Create(graph, 1);
                top.ConnectInput(0, Input(), 0, shape == "half" ? 0.5f : 1f);
                return top;
            }
            // Two inputs: the same clip at 0.25 + 0.25, 0 + 0, NaN + 1 and -0.25 + 1.
            float[] pair = shape == "pairLow" ? new[] { 0.25f, 0.25f } : shape == "zero" ? new[] { 0f, 0f }
                : shape == "nan" ? new[] { float.NaN, 1f } : shape == "negative" ? new[] { -0.25f, 1f } : null;
            if (pair != null)
            {
                top = AnimationMixerPlayable.Create(graph, 2);
                top.ConnectInput(0, Input(), 0, pair[0]);
                top.ConnectInput(1, Input(), 0, pair[1]);
                return top;
            }
            top = AnimationMixerPlayable.Create(graph, 3);
            top.ConnectInput(0, Input(), 0, 0.2f);
            top.ConnectInput(1, Input(), 0, 0.3f);
            top.ConnectInput(2, Input(), 0, 0.5f);
            return top;
        }

        static (Vector3 Position, Quaternion Rotation) Motion(string shape, AnimationClip clip, bool otherAnimatorOutput = false)
        {
            var root = Rig(out var animator, out var avatar);
            var otherRoot = otherAnimatorOutput ? Rig(out _, out _) : null;
            var graph = PlayableGraph.Create("human-shape-" + shape);
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                Playable source;
                AnimationMixerPlayable top = default;
                if (shape == "direct")
                {
                    var p = AnimationClipPlayable.Create(graph, clip);
                    p.SetApplyFootIK(false);
                    source = p;
                }
                else source = HumanShape(graph, clip, shape, out top);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(source);
                if (otherAnimatorOutput)
                {
                    // A second character driven by the same graph.
                    var p = AnimationClipPlayable.Create(graph, clip);
                    p.SetApplyFootIK(false);
                    AnimationPlayableOutput.Create(graph, "other", otherRoot.GetComponent<Animator>()).SetSourcePlayable(p);
                }
                graph.Evaluate(0f);
                if (shape == "live")
                {
                    // Weights changed between evaluations, still summing to one.
                    top.SetInputWeight(0, 0.6f);
                    top.SetInputWeight(1, 0f);
                    top.SetInputWeight(2, 0.4f);
                }
                graph.Evaluate(0.25f);
                return (animator.deltaPosition, animator.deltaRotation);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                if (otherRoot != null)
                {
                    Object.DestroyImmediate(otherRoot.GetComponent<Animator>().avatar);
                    Object.DestroyImmediate(otherRoot);
                }
            }
        }

        // Each Animator has one output; the graph's other outputs drive other Animators.
        [Theory]
        [InlineData("direct")]
        [InlineData("three")]
        public void OutputsForOtherAnimatorsInTheGraphKeepRootMotion(string shape)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var clip = Clip();
            try
            {
                var alone = Motion(shape, clip);
                var shared = Motion(shape, clip, otherAnimatorOutput: true);
                Assert.True(alone.Position.magnitude > 0.1f);
                Near.Equal(alone.Position, shared.Position, 1e-5f);
                Near.SameRotation(alone.Rotation, shared.Rotation, 1e-3f);
            }
            finally
            {
                Object.DestroyImmediate(clip);
                ProjectInfo.UnityVersion = version;
            }
        }

        // Unity 6000.0.71f1 (animculling humanMixerShape): any input count, nesting, input weights
        // changed between evaluations and foot IK compose root motion through the humanoid blend.
        [Theory]
        [InlineData("three")]
        [InlineData("nested")]
        [InlineData("one")]
        [InlineData("live")]
        [InlineData("footIK")]
        public void UnitSumHumanMixerShapesMoveAsTheirClip(string shape)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var clip = Clip();
            try
            {
                var direct = Motion("direct", clip);
                var mixed = Motion(shape, clip);
                Assert.True(direct.Position.magnitude > 0.1f);
                Near.Equal(direct.Position, mixed.Position, 1e-5f);
                Near.SameRotation(direct.Rotation, mixed.Rotation, 1e-3f);
            }
            finally
            {
                Object.DestroyImmediate(clip);
                ProjectInfo.UnityVersion = version;
            }
        }

        // Unity 6000.0.71f1 (animculling humanMixerShape low/zero/half/nan/negative): the inputs sum
        // unnormalized, the identity taking the rest below one; NaN and negative weights count as
        // nothing. The same clip twice at 0.25 therefore moves as it does once at 0.5 (a
        // normalized blend would move as the clip itself), and at 0 + 0 not at all.
        [Fact]
        public void HumanMixerWeightsSumUnnormalized()
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var clip = Clip();
            try
            {
                var direct = Motion("direct", clip);
                var half = Motion("half", clip);
                var pair = Motion("pairLow", clip);
                Assert.True(direct.Position.magnitude > 0.1f);
                Assert.True(half.Position.magnitude < 0.75f * direct.Position.magnitude);
                Near.Equal(half.Position, pair.Position, 1e-5f);
                Near.SameRotation(half.Rotation, pair.Rotation, 1e-3f);
                var zero = Motion("zero", clip);
                Near.Equal(Vector3.zero, zero.Position, 1e-5f);
                foreach (var ignored in new[] { "nan", "negative" })
                {
                    var motion = Motion(ignored, clip);
                    Near.Equal(direct.Position, motion.Position, 1e-5f);
                    Near.SameRotation(direct.Rotation, motion.Rotation, 1e-3f);
                }
            }
            finally
            {
                Object.DestroyImmediate(clip);
                ProjectInfo.UnityVersion = version;
            }
        }

        // An AnimationMixerPlayable stores a negative input weight as 0 and keeps NaN; a plain
        // Playable keeps both (animculling humanMixerShape/negative and nan read them back).
        [Fact]
        public void MixerInputWeightsStoreNegativeAsZero()
        {
            var graph = PlayableGraph.Create("mixer-weights");
            try
            {
                var mixer = AnimationMixerPlayable.Create(graph, 2);
                var plain = Playable.Create(graph, 1);
                mixer.ConnectInput(0, Playable.Create(graph), 0, -0.25f);
                mixer.ConnectInput(1, Playable.Create(graph), 0, float.NaN);
                plain.ConnectInput(0, Playable.Create(graph), 0, -0.25f);
                Assert.Equal(0f, mixer.GetInputWeight(0));
                Assert.True(float.IsNaN(mixer.GetInputWeight(1)));
                mixer.SetInputWeight(1, -2f);
                Assert.Equal(0f, mixer.GetInputWeight(1));
                Assert.Equal(-0.25f, plain.GetInputWeight(0));
            }
            finally { graph.Destroy(); }
        }

        // A visibility return after the weights changed since the retained sample blends the
        // retained clip poses and steps with the current weights (animculling humanMixerShape/live
        // and genericMixerSum/liveCulled); the weights hash tells whether they changed.
        [Fact]
        public void TreeWeightsChangeOnlyWithAWeightAtAnyDepth()
        {
            var clip = Clip();
            var graph = PlayableGraph.Create("human-weights");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                HumanShape(graph, clip, "nested", out var top);
                var node = PlayableGraphData.Get(top.GetHandle());
                var inner = PlayableGraphData.Get(top.GetInput(1).GetHandle());
                int original = MixerKind.TreeWeights(node);
                graph.Evaluate(0.25f);
                Assert.Equal(original, MixerKind.TreeWeights(node));
                top.SetInputWeight(0, 0.3f);
                Assert.NotEqual(original, MixerKind.TreeWeights(node));
                top.SetInputWeight(0, 0.4f);
                Assert.Equal(original, MixerKind.TreeWeights(node));
                top.GetInput(1).SetInputWeight(0, 0.25f);
                Assert.NotEqual(original, MixerKind.TreeWeights(node));
                Assert.NotEqual(MixerKind.TreeWeights(inner), MixerKind.TreeWeights(node));
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(clip);
            }
        }

        [Theory]
        [InlineData(TestRelease.Unmeasured, "shared", false)]
        [InlineData(TestRelease.Unmeasured, "fractional", false)]
        [InlineData("6000.4.2f1", "shared", false)]
        [InlineData("6000.4.2f1", "fractional", false)]
        [InlineData(TestRelease.Measured, "shared", true)]
        [InlineData(TestRelease.Measured, "fractional", true)]
        public void UnmeasuredHumanMixerContextsStayDiagnostic(string release, string context, bool measured)
        {
            using var pin = TestRelease.Pin(release);
            var root = Rig(out var animator, out var avatar);
            var clip = Clip();
            var graph = PlayableGraph.Create("unsupported-human-mixer");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            var logger = Debug.unityLogger;
            var previous = logger.logHandler;
            bool enabled = logger.logEnabled;
            var filter = logger.filterLogType;
            var logs = new Logs();
            logger.logHandler = logs;
            logger.logEnabled = true;
            logger.filterLogType = LogType.Log;
            try
            {
                var first = AnimationClipPlayable.Create(graph, clip);
                var second = AnimationClipPlayable.Create(graph, clip);
                first.SetApplyFootIK(false);
                second.SetApplyFootIK(false);
                var mixer = AnimationMixerPlayable.Create(graph, 2);
                const float firstWeight = 0.25f;
                mixer.ConnectInput(0, first, 0, firstWeight);
                mixer.ConnectInput(1, second, 0, 1f - firstWeight);
                var output = AnimationPlayableOutput.Create(graph, "animation", animator);
                output.SetSourcePlayable(mixer);
                if (context == "fractional") output.SetWeight(0.5f);
                if (context == "shared")
                {
                    // The clip also feeds another mixer through its second output port.
                    first.SetOutputCount(2);
                    var other = AnimationMixerPlayable.Create(graph, 1);
                    other.ConnectInput(0, first, 1, 1f);
                }
                const string diagnostic = "Animator root motion of unsupported humanoid mixer output";
                int hits = 0;
                foreach (var hit in Stubs.HitReport()) if (hit.Key == diagnostic) hits = hit.Value;
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                int after = 0;
                foreach (var hit in Stubs.HitReport()) if (hit.Key == diagnostic) after = hit.Value;
                Assert.Equal(!measured, after > hits);
                if (!measured)
                {
                    if (hits == 0) Assert.Contains(logs.Messages, message => message.Contains("remain unsupported"));
                    Near.Equal(Vector3.zero, root.transform.position, 1e-5f);
                    Near.Equal(Vector3.zero, animator.deltaPosition, 1e-5f);
                }
                else
                {
                    float expectedX = context == "fractional" ? 0.25f : 0.5f;
                    Near.Equal(expectedX, root.transform.position.x, 1e-4f);
                    Near.Equal(expectedX, animator.deltaPosition.x, 1e-4f);
                }
            }
            finally
            {
                logger.logHandler = previous;
                logger.logEnabled = enabled;
                logger.filterLogType = filter;
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }

        sealed class PassthroughBehaviour : PlayableBehaviour { }

        sealed class RootMotionConsumer : MonoBehaviour
        {
            internal Vector3 TotalDelta;
            internal int CallCount;
            internal bool ApplyToTransform = true;

            void OnAnimatorMove()
            {
                var anim = GetComponent<Animator>();
                TotalDelta += anim.deltaPosition;
                CallCount++;
                if (ApplyToTransform)
                {
                    transform.position += anim.deltaPosition;
                    transform.rotation *= anim.deltaRotation;
                }
            }
        }

        /// <summary>Standard Unity 6000.x humanoid PlayableGraph root motion: a Passthrough
        /// ScriptPlayable above an AnimationLayerMixerPlayable (with unused/empty weight-0 layers)
        /// above an AnimationMixerPlayable blending mirrored, unmirrored, and nested mixer clips
        /// delivers deltaPosition and world translation across measured (6000.0) and unmeasured
        /// (6000.3, 6000.4) releases, while unmeasured-only features such as OverrideLoopTime
        /// retain their fallback diagnostic.</summary>
        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        [InlineData("6000.4.2f1")]
        public void PassthroughLayerMixerAndMirroredClipsApplyRootMotionAcrossReleases(string release)
        {
            using var pin = TestRelease.Pin(release);
            const string composedDiagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == composedDiagnostic).Value;

            var root = Rig(out var animator, out var avatar);
            var consumer = root.AddComponent<RootMotionConsumer>();
            var forward = Clip(turn: false);
            var mirrored = Clip(turn: false);
            mirrored.m_Mirror = true;
            var reverse = Clip(turn: false);
            reverse.m_Curves.Clear();
            reverse.m_Curves.Add(new ClipCurve { Binding = new CurveBinding { Path = "", Attribute = "RootT.x", ClassId = 95 }, Curve = AnimationCurve.Linear(0f, 0f, 1f, -4f) });
            reverse.m_Curves.Add(new ClipCurve { Binding = new CurveBinding { Path = "", Attribute = "RootT.y", ClassId = 95 }, Curve = AnimationCurve.Linear(0f, 1f, 1f, 1f) });
            reverse.m_Curves.Add(new ClipCurve { Binding = new CurveBinding { Path = "", Attribute = "RootQ.w", ClassId = 95 }, Curve = AnimationCurve.Linear(0f, 1f, 1f, 1f) });
            reverse.m_Version++;

            var noRootMask = new AvatarMask();
            noRootMask.SetHumanoidBodyPartActive(AvatarMaskBodyPart.Root, false);

            var graph = PlayableGraph.Create("passthrough-human-layer-mixer");
            graph.SetTimeUpdateMode(DirectorUpdateMode.GameTime);
            try
            {
                var passthrough = ScriptPlayable<PassthroughBehaviour>.Create(graph, 1);
                passthrough.SetTraversalMode(PlayableTraversalMode.Passthrough);

                var layerMixer = AnimationLayerMixerPlayable.Create(graph, 3);
                var mixer = AnimationMixerPlayable.Create(graph, 6);
                var nested = AnimationMixerPlayable.Create(graph, 2);
                var unusedOverlay = AnimationMixerPlayable.Create(graph, 2);

                var clipA = AnimationClipPlayable.Create(graph, forward);
                var clipMirrored = AnimationClipPlayable.Create(graph, mirrored);
                var clipNested = AnimationClipPlayable.Create(graph, forward);
                clipA.SetApplyFootIK(false);
                clipMirrored.SetApplyFootIK(false);
                clipNested.SetApplyFootIK(false);

                nested.ConnectInput(0, clipNested, 0, 1f);
                mixer.ConnectInput(0, clipA, 0, 0.6f);
                mixer.ConnectInput(1, clipMirrored, 0, 0.2f);
                mixer.ConnectInput(2, nested, 0, 0.2f);
                // Ports 3..5 intentionally left disconnected (as in dynamic clip-pool mixers).

                layerMixer.ConnectInput(0, mixer, 0, 1f);
                layerMixer.ConnectInput(1, unusedOverlay, 0, 0f);
                // Layer 2 intentionally left disconnected at weight 0.

                passthrough.ConnectInput(0, layerMixer, 0, 1f);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(passthrough);

                int beforeHits = Hits();
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                // Expected X delta: (0.6 * +2 + 0.2 * -2 + 0.2 * +2) * 0.25 = +0.30.
                Assert.Equal(beforeHits, Hits());
                Assert.True(consumer.CallCount >= 2);
                Near.Equal(0.3f, root.transform.position.x, 1e-4f);
                Near.Equal(0.3f, consumer.TotalDelta.x, 1e-4f);

                // Blend 100% onto the mirrored clip: root must translate along -X (-0.5 over 0.25s).
                mixer.SetInputWeight(0, 0f);
                mixer.SetInputWeight(1, 1f);
                mixer.SetInputWeight(2, 0f);
                var posBeforeMirror = root.transform.position;
                graph.Evaluate(0.25f);
                Near.Equal(-0.5f, root.transform.position.x - posBeforeMirror.x, 1e-4f);

                // Control 1: an override layer with AvatarMaskBodyPart.Root disabled leaves layer 0's root motion intact.
                var overlayClip = AnimationClipPlayable.Create(graph, reverse);
                overlayClip.SetApplyFootIK(false);
                unusedOverlay.ConnectInput(0, overlayClip, 0, 1f);
                layerMixer.SetLayerMaskFromAvatarMask(1, noRootMask);
                layerMixer.SetInputWeight(1, 1f);
                var posBeforeMaskedOverlay = root.transform.position;
                graph.Evaluate(0.25f);
                Near.Equal(-0.5f, root.transform.position.x - posBeforeMaskedOverlay.x, 1e-4f);

                // Control 2: unmeasured-only OverrideLoopTime retains fallback diagnostic on unmeasured releases.
                clipMirrored.SetOverrideLoopTime(true);
                int hitsBeforeOverride = Hits();
                var posBeforeOverride = root.transform.position;
                graph.Evaluate(0.25f);
                if (release == TestRelease.Measured)
                {
                    Assert.Equal(hitsBeforeOverride, Hits());
                    Near.Equal(-0.5f, root.transform.position.x - posBeforeOverride.x, 1e-4f);
                }
                else
                {
                    Assert.True(Hits() > hitsBeforeOverride);
                    Near.Equal(0f, root.transform.position.x - posBeforeOverride.x, 1e-5f);
                }
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(noRootMask);
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(forward);
                Object.DestroyImmediate(mirrored);
                Object.DestroyImmediate(reverse);
            }
        }

        /// <summary>A mixer of clips with only some of the body's rotation curves moves the root
        /// as the humanoid sampler does (6000.0.71f1, tests/projects/humanoid bodyGraph.partial,
        /// bodyGraph.w): a clip without RootQ.w mixed with itself at 0.25 and 0.75, or at 0 and 1,
        /// moves and turns the root as the clip alone does, without the unsupported-mixer
        /// diagnostic. Control: the clip alone does move and turn it.</summary>
        [Theory]
        [InlineData(0.25f)]
        [InlineData(0f)]
        [InlineData(1f)]
        public void AMixerOfClipsWithSomeBodyRotationCurvesMovesTheRoot(float firstWeight)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var clip = Clip();
            clip.m_Curves.RemoveAll(curve => curve.Binding.Attribute == "RootQ.w");
            clip.m_Version++;
            (Vector3 Position, Quaternion Rotation) Play(bool mixed)
            {
                var root = Rig(out var animator, out var avatar);
                var graph = PlayableGraph.Create("sparse-human-mixer");
                graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                try
                {
                    var first = AnimationClipPlayable.Create(graph, clip);
                    first.SetApplyFootIK(false);
                    Playable source = first;
                    if (mixed)
                    {
                        var second = AnimationClipPlayable.Create(graph, clip);
                        second.SetApplyFootIK(false);
                        var mixer = AnimationMixerPlayable.Create(graph, 2);
                        mixer.ConnectInput(0, first, 0, firstWeight);
                        mixer.ConnectInput(1, second, 0, 1f - firstWeight);
                        source = mixer;
                    }
                    AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(source);
                    graph.Evaluate(0f);
                    graph.Evaluate(0.25f);
                    graph.Evaluate(0.25f);
                    return (root.transform.position, root.transform.rotation);
                }
                finally
                {
                    graph.Destroy();
                    Object.DestroyImmediate(root);
                    Object.DestroyImmediate(avatar);
                }
            }
            try
            {
                const string diagnostic = "Animator root motion of unsupported humanoid mixer output";
                int Hits()
                {
                    foreach (var hit in Stubs.HitReport()) if (hit.Key == diagnostic) return hit.Value;
                    return 0;
                }
                var alone = Play(false);
                Assert.True(alone.Position.x > 0.5f);
                Assert.True(Quaternion.Angle(Quaternion.identity, alone.Rotation) > 5f);
                int before = Hits();
                var mixed = Play(true);
                Assert.Equal(before, Hits());
                Near.Equal(alone.Position, mixed.Position, 1e-4f);
                Assert.True(Quaternion.Angle(alone.Rotation, mixed.Rotation) < 0.01f);
            }
            finally
            {
                Object.DestroyImmediate(clip);
                ProjectInfo.UnityVersion = version;
            }
        }

        sealed class Logs : ILogHandler
        {
            internal readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Messages.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => Messages.Add(exception.ToString());
        }

        struct NoopJob : IAnimationJob
        {
            public void ProcessRootMotion(AnimationStream stream) { }
            public void ProcessAnimation(AnimationStream stream) { }
        }

        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        [InlineData("6000.4.2f1")]
        public void HumanoidOutputWithNullSourceDoesNotThrow(string release)
        {
            using var pin = TestRelease.Pin(release);
            var root = Rig(out var animator, out var avatar);
            var graph = PlayableGraph.Create("null-source-human");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "animation", animator);
                // Unset source (o.Source == null).
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                Near.Equal(Vector3.zero, root.transform.position, 1e-5f);

                // Explicit Playable.Null source after being connected once.
                var clip = Clip(turn: false);
                try
                {
                    output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                    graph.Evaluate(0f);
                    output.SetSourcePlayable(Playable.Null);
                    graph.Evaluate(0.25f);
                    Near.Equal(Vector3.zero, root.transform.position, 1e-5f);
                }
                finally { Object.DestroyImmediate(clip); }
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
            }
        }

        [Theory]
        [InlineData(TestRelease.Unmeasured)]
        [InlineData("6000.4.2f1")]
        public void UnmeasuredMultiInputJobAndSharedDirectClipStayDiagnostic(string release)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;

            // 1. Two-input AnimationScriptPlayable must NOT pass through on unmeasured releases.
            var rootA = Rig(out var animA, out var avatarA);
            var clipA = Clip(turn: false);
            var graphA = PlayableGraph.Create("multi-input-job-unmeasured");
            graphA.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var job = AnimationScriptPlayable.Create(graphA, new NoopJob(), 2);
                var c0 = AnimationClipPlayable.Create(graphA, clipA);
                var c1 = AnimationClipPlayable.Create(graphA, clipA);
                c0.SetApplyFootIK(false);
                c1.SetApplyFootIK(false);
                job.ConnectInput(0, c0, 0, 1f);
                job.ConnectInput(1, c1, 0, 0.5f);
                AnimationPlayableOutput.Create(graphA, "animation", animA).SetSourcePlayable(job);
                int before = Hits();
                graphA.Evaluate(0f);
                graphA.Evaluate(0.25f);
                Assert.True(Hits() > before);
                Near.Equal(Vector3.zero, rootA.transform.position, 1e-5f);
            }
            finally
            {
                graphA.Destroy();
                Object.DestroyImmediate(rootA);
                Object.DestroyImmediate(avatarA);
                Object.DestroyImmediate(clipA);
            }

            // 2. Direct AnimationClipPlayable shared via SetOutputCount(2) stays diagnostic on unmeasured releases.
            var rootB = Rig(out var animB, out var avatarB);
            var clipB = Clip(turn: false);
            var graphB = PlayableGraph.Create("shared-direct-clip-unmeasured");
            graphB.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var direct = AnimationClipPlayable.Create(graphB, clipB);
                direct.SetApplyFootIK(false);
                direct.SetOutputCount(2);
                var other = AnimationMixerPlayable.Create(graphB, 1);
                other.ConnectInput(0, direct, 1, 1f);
                AnimationPlayableOutput.Create(graphB, "animation", animB).SetSourcePlayable(direct);
                int before = Hits();
                graphB.Evaluate(0f);
                graphB.Evaluate(0.25f);
                Assert.True(Hits() > before);
                Near.Equal(Vector3.zero, rootB.transform.position, 1e-5f);
            }
            finally
            {
                graphB.Destroy();
                Object.DestroyImmediate(rootB);
                Object.DestroyImmediate(avatarB);
                Object.DestroyImmediate(clipB);
            }
        }

        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        [InlineData("6000.4.2f1")]
        public void MixWrapperAndControllerUnderLayerMixerAndNanEmptyLayerMoveAcrossReleases(string release)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;

            var root = Rig(out var animator, out var avatar);
            var clip = Clip(turn: false);
            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            ctrl.layers[0].stateMachine.AddState("Walk").motion = clip;

            var graph = PlayableGraph.Create("mix-wrapper-ctrl-layer");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                // Single-input PlayableTraversalMode.Mix ScriptPlayable wrapper above LayerMixer
                // with humanoid AnimatorControllerPlayable on layer 0 and an empty NaN-weight
                // sub-mixer on layer 1.
                var wrapper = ScriptPlayable<PassthroughBehaviour>.Create(graph, 1);
                wrapper.SetTraversalMode(PlayableTraversalMode.Mix);
                var layerMixer = AnimationLayerMixerPlayable.Create(graph, 2);
                var ctrlPlayable = AnimatorControllerPlayable.Create(graph, ctrl);
                var emptyOverlay = AnimationMixerPlayable.Create(graph, 1);
                layerMixer.ConnectInput(0, ctrlPlayable, 0, 1f);
                layerMixer.ConnectInput(1, emptyOverlay, 0, float.NaN);
                wrapper.ConnectInput(0, layerMixer, 0, 1f);
                AnimationPlayableOutput.Create(graph, "animation", animator).SetSourcePlayable(wrapper);

                int before = Hits();
                graph.Evaluate(0f);
                graph.Evaluate(0.25f);
                Assert.Equal(before, Hits());
                Near.Equal(0.5f, root.transform.position.x, 1e-4f);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(ctrl);
                Object.DestroyImmediate(clip);
            }
        }

        [Theory]
        [InlineData(TestRelease.Unmeasured, true)]
        [InlineData(TestRelease.Measured, false)]
        public void SeparateManualGraphsRetainTheMultipleOutputDiagnostic(string release, bool expectsDiagnostic)
        {
            using var pin = TestRelease.Pin(release);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;
            var root = Rig(out var animator, out var avatar);
            var clip = Clip();
            var first = Graph(animator, clip, out _);
            var second = Graph(animator, clip, out _);
            var logger = Debug.unityLogger;
            var previous = logger.logHandler;
            bool enabled = logger.logEnabled;
            var filter = logger.filterLogType;
            var logs = new Logs();
            logger.logHandler = logs;
            logger.logEnabled = true;
            logger.filterLogType = LogType.Log;
            try
            {
                int before = Hits();
                first.Evaluate(0f);
                first.Evaluate(0.25f);
                second.Evaluate(0.25f);
                Assert.Equal(expectsDiagnostic, Hits() > before);
                if (expectsDiagnostic)
                {
                    if (before == 0)
                        Assert.Contains(logs.Messages, message => message.Contains("one full-weight output of a humanoid clip"));
                    Near.Equal(Vector3.zero, root.transform.position, 1e-5f);
                    Near.Equal(Vector3.zero, animator.deltaPosition, 1e-5f);
                }
                else
                {
                    Assert.True(root.transform.position.x > 0.5f);
                }
            }
            finally
            {
                logger.logHandler = previous;
                logger.logEnabled = enabled;
                logger.filterLogType = filter;
                second.Destroy();
                first.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }
    }
}
