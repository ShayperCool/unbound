using System;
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
    /// <summary>
    /// Unit tests and edge-case controls for AnimationOffsetPlayable, AnimationMotionXToDeltaPlayable,
    /// AnimationRemoveScalePlayable, AnimationPosePlayable, and composed humanoid playable root-motion
    /// graphs (measured on Unity 6000.0.71f1, tests/projects/playablemotion; unmeasured release
    /// families retain the earlier diagnostic fallback).
    /// </summary>
    [Collection("Animation")]
    public class PlayableMotionExtendedTests
    {
        static GameObject GenericRig(out Animator animator, bool applyRootMotion = true, Vector3? scale = null)
        {
            var go = new GameObject("GenericActor");
            if (scale.HasValue) go.transform.localScale = scale.Value;
            animator = go.AddComponent<Animator>();
            animator.applyRootMotion = applyRootMotion;
            return go;
        }

        static GameObject HumanRig(out Animator animator, out Avatar avatar, bool applyRootMotion = true, float humanScale = 1f)
        {
            var go = new GameObject("HumanActor");
            avatar = Avatar.Create();
            avatar.SetConstant(new AvatarConstant
            {
                AvatarSkeleton = new Skeleton(1, 0),
                HumanSkeletonIndexArray = new[] { 0 },
                Human = new Human { Skeleton = new Skeleton(1, 0), Scale = humanScale },
            });
            animator = go.AddComponent<Animator>();
            animator.avatar = avatar;
            animator.applyRootMotion = applyRootMotion;
            animator.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
            return go;
        }

        static AnimationClip GenericRootClip(Vector3 start, Vector3 end, float yawStartDeg = 0f, float yawEndDeg = 0f, bool withScale = false)
        {
            var clip = new AnimationClip();
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, start.x, 1f, end.x));
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, start.y, 1f, end.y));
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Linear(0f, start.z, 1f, end.z));
            if (yawStartDeg != 0f || yawEndDeg != 0f)
                clip.SetCurve("", typeof(Transform), "localEulerAnglesRaw.y", AnimationCurve.Linear(0f, yawStartDeg, 1f, yawEndDeg));
            if (withScale)
            {
                clip.SetCurve("", typeof(Transform), "m_LocalScale.x", AnimationCurve.Linear(0f, 1f, 1f, 3f));
                clip.SetCurve("", typeof(Transform), "m_LocalScale.y", AnimationCurve.Linear(0f, 1f, 1f, 2f));
                clip.SetCurve("", typeof(Transform), "m_LocalScale.z", AnimationCurve.Linear(0f, 1f, 1f, 0.5f));
            }
            return clip;
        }

        static AnimationClip HumanClip(float distX, bool loop = true, bool mirror = false)
        {
            var clip = new AnimationClip { m_LoopTime = loop, m_Mirror = mirror };
            void Add(string attr, float a, float b) => clip.m_Curves.Add(new ClipCurve
            {
                Binding = new CurveBinding { Path = "", Attribute = attr, ClassId = 95 },
                Curve = AnimationCurve.Linear(0f, a, 1f, b),
            });
            Add("RootT.x", 0f, distX);
            Add("RootT.y", 1f, 1f);
            Add("RootQ.x", 0f, 0f);
            Add("RootQ.y", 0f, 0f);
            Add("RootQ.z", 0f, 0f);
            Add("RootQ.w", 1f, 1f);
            clip.m_Version++;
            return clip;
        }

        struct ReadWriteVelocityJob : IAnimationJob
        {
            public bool Write;
            public Vector3 WriteVel;
            public Vector3 WriteAng;
            public static Vector3 SeenRootVel, SeenRootRmPos, SeenAnimVel;
            public static Quaternion SeenRootRmRot;

            public void ProcessRootMotion(AnimationStream stream)
            {
                SeenRootVel = stream.velocity;
                SeenRootRmPos = stream.rootMotionPosition;
                SeenRootRmRot = stream.rootMotionRotation;
                if (Write)
                {
                    stream.velocity = WriteVel;
                    stream.angularVelocity = WriteAng;
                }
            }

            public void ProcessAnimation(AnimationStream stream)
            {
                SeenAnimVel = stream.velocity;
            }
        }

        [Fact]
        public void OffsetPlayableNormalizesRotationAndGuardsZeroQuaternion()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var g = PlayableGraph.Create("offset-rot-norm");
            try
            {
                var off = AnimationOffsetPlayable.Create(g, new Vector3(1f, 2f, 3f), new Quaternion(0f, 2f, 0f, 2f), 1);
                var q = off.GetRotation();
                Near.Equal(new Quaternion(0f, 0.70710677f, 0f, 0.70710677f), q, 1e-5f);

                off.SetRotation(new Quaternion(0f, 0f, 0f, 0f));
                Near.Equal(Quaternion.identity, off.GetRotation(), 1e-6f);
            }
            finally { g.Destroy(); }
        }

        [Fact]
        public void MotionXToDeltaDefaultsAndRemoveStartOffsetControl()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var clip = GenericRootClip(new Vector3(1f, 0f, 0f), new Vector3(5f, 0f, 0f), 10f, 100f);
            var g = PlayableGraph.Create("m2d-defaults");
            try
            {
                var m2d = AnimationMotionXToDeltaPlayable.Create(g);
                Assert.True(m2d.IsAbsoluteMotion());
                m2d.SetAbsoluteMotion(false);
                Assert.False(m2d.IsAbsoluteMotion());

                var cp = AnimationClipPlayable.Create(g, clip);
                Assert.False(cp.GetRemoveStartOffset());
                cp.SetRemoveStartOffset(true);
                Assert.True(cp.GetRemoveStartOffset());
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(clip);
            }

            // Control: RemoveStartOffset changes step 0 absolute placement from (1,0,0) to (0,0,0).
            Vector3 RunRso(bool removeStartOffset)
            {
                var go = GenericRig(out var anim, applyRootMotion: true);
                go.transform.localPosition = new Vector3(5f, 0f, 0f);
                var graph = PlayableGraph.Create("m2d-rso-" + removeStartOffset);
                graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                try
                {
                    var cp = AnimationClipPlayable.Create(graph, clip);
                    cp.SetRemoveStartOffset(removeStartOffset);
                    var m2d = AnimationMotionXToDeltaPlayable.Create(graph);
                    graph.Connect(cp, 0, m2d, 0);
                    m2d.SetInputWeight(0, 1f);
                    AnimationPlayableOutput.Create(graph, "Out", anim).SetSourcePlayable(m2d);
                    graph.Evaluate(0f);
                    return go.transform.position;
                }
                finally
                {
                    graph.Destroy();
                    Object.DestroyImmediate(go);
                }
            }

            var clip2 = GenericRootClip(new Vector3(1f, 0f, 0f), new Vector3(5f, 0f, 0f), 10f, 100f);
            try
            {
                clip = clip2;
                Near.Equal(new Vector3(1f, 0f, 0f), RunRso(false), 1e-4f);
                Near.Equal(Vector3.zero, RunRso(true), 1e-4f);
            }
            finally { Object.DestroyImmediate(clip2); }
        }

        [Fact]
        public void MotionXToDeltaAndRemoveScaleGuardZeroScaleWithoutNaN()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var go = GenericRig(out var anim, applyRootMotion: true, scale: new Vector3(0f, 1f, 0f));
            var clip = GenericRootClip(Vector3.zero, new Vector3(4f, 2f, 0f));
            var g = PlayableGraph.Create("zero-scale-guard");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var cp = AnimationClipPlayable.Create(g, clip);
                var rs = AnimationRemoveScalePlayable.Create(g, 1);
                g.Connect(cp, 0, rs, 0); rs.SetInputWeight(0, 1f);
                var m2d = AnimationMotionXToDeltaPlayable.Create(g);
                m2d.SetAbsoluteMotion(false);
                g.Connect(rs, 0, m2d, 0); m2d.SetInputWeight(0, 1f);
                AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(m2d);
                g.Evaluate(0f);
                g.Evaluate(0.25f);
                Assert.False(float.IsNaN(anim.deltaPosition.x) || float.IsInfinity(anim.deltaPosition.x));
                Assert.False(float.IsNaN(anim.deltaPosition.y) || float.IsInfinity(anim.deltaPosition.y));
                Assert.False(float.IsNaN(anim.deltaPosition.z) || float.IsInfinity(anim.deltaPosition.z));
                Near.Equal(0.5f, anim.deltaPosition.y, 1e-4f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void RemoveScalePreservesScaleCurvesAndDividesHumanoidDeltaByHumanScale()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            // Generic: localScale curves are preserved unchanged.
            var gen = GenericRig(out var genAnim, applyRootMotion: true);
            var scaleClip = GenericRootClip(Vector3.zero, new Vector3(4f, 0f, 0f), withScale: true);
            var gg = PlayableGraph.Create("remscale-gen");
            gg.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var rs = AnimationRemoveScalePlayable.Create(gg, 1);
                gg.Connect(AnimationClipPlayable.Create(gg, scaleClip), 0, rs, 0);
                rs.SetInputWeight(0, 1f);
                AnimationPlayableOutput.Create(gg, "Out", genAnim).SetSourcePlayable(rs);
                gg.Evaluate(0f);
                gg.Evaluate(0.25f);
                Near.Equal(new Vector3(1.5f, 1.25f, 0.875f), gen.transform.localScale, 1e-4f);
            }
            finally
            {
                gg.Destroy();
                Object.DestroyImmediate(gen);
                Object.DestroyImmediate(scaleClip);
            }

            // Humanoid: divides delta by humanScale so actor moves by clip units regardless of humanScale.
            var hum = HumanRig(out var humAnim, out var avatar, applyRootMotion: true, humanScale: 2.5f);
            var hclip = HumanClip(4f);
            var hg = PlayableGraph.Create("remscale-hum");
            hg.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var cp = AnimationClipPlayable.Create(hg, hclip);
                cp.SetApplyFootIK(false);
                var rs = AnimationRemoveScalePlayable.Create(hg, 1);
                hg.Connect(cp, 0, rs, 0); rs.SetInputWeight(0, 1f);
                AnimationPlayableOutput.Create(hg, "Out", humAnim).SetSourcePlayable(rs);
                hg.Evaluate(0f);
                hg.Evaluate(0.25f);
                // Clip moves +1.0 in 0.25s; without RemoveScale humanScale=2.5 would move +2.5.
                Near.Equal(1f, humAnim.deltaPosition.x, 1e-4f);
            }
            finally
            {
                hg.Destroy();
                Object.DestroyImmediate(hum);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(hclip);
            }
        }

        [Fact]
        public void PosePlayableDefaultsSettersAndSafeEvaluation()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var go = GenericRig(out var anim, applyRootMotion: true);
            var g = PlayableGraph.Create("pose-safe");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var pose = AnimationPosePlayable.Create(g);
                Assert.False(pose.GetMustReadPreviousPose());
                Assert.False(pose.GetReadDefaultPose());
                Assert.False(pose.GetApplyFootIK());

                pose.SetMustReadPreviousPose(true);
                pose.SetReadDefaultPose(true);
                pose.SetApplyFootIK(true);
                Assert.True(pose.GetMustReadPreviousPose());
                Assert.True(pose.GetReadDefaultPose());
                Assert.True(pose.GetApplyFootIK());

                AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(pose);
                g.Evaluate(0f);
                g.Evaluate(0.25f);
                // Auto-resets MustReadPreviousPose after capture and never crashes.
                Assert.False(pose.GetMustReadPreviousPose());
                Near.Equal(Vector3.zero, anim.deltaPosition, 1e-5f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void HumanoidOverrideLoopTimeControlsClampingAndWrapping()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            float StepPastEnd(bool clipLoops, bool overrideLoop, bool overrideValue)
            {
                var go = HumanRig(out var anim, out var avatar, applyRootMotion: true);
                var clip = HumanClip(4f, loop: clipLoops);
                var g = PlayableGraph.Create("human-loop-override");
                g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                try
                {
                    var cp = AnimationClipPlayable.Create(g, clip);
                    cp.SetApplyFootIK(false);
                    cp.SetOverrideLoopTime(overrideLoop);
                    cp.SetLoopTime(overrideValue);
                    AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(cp);
                    g.Evaluate(0f);
                    g.Evaluate(1.1f);
                    g.Evaluate(0.25f); // 1.1 -> 1.35: 0 if clamped, +1.0 if looping
                    return anim.deltaPosition.x;
                }
                finally
                {
                    g.Destroy();
                    Object.DestroyImmediate(go);
                    Object.DestroyImmediate(avatar);
                    Object.DestroyImmediate(clip);
                }
            }

            // Looping clip forced non-looping stops moving past 1.0 (control: unoverridden keeps moving).
            Near.Equal(1f, StepPastEnd(clipLoops: true, overrideLoop: false, overrideValue: false), 1e-4f);
            Near.Equal(0f, StepPastEnd(clipLoops: true, overrideLoop: true, overrideValue: false), 1e-4f);
            // Non-looping clip forced looping wraps and keeps moving past 1.0 (control: unoverridden stops).
            Near.Equal(0f, StepPastEnd(clipLoops: false, overrideLoop: false, overrideValue: true), 1e-4f);
            Near.Equal(1f, StepPastEnd(clipLoops: false, overrideLoop: true, overrideValue: true), 1e-4f);
        }

        [Fact]
        public void HumanoidJobVelocityWritesAndNoProcessInputsMoveRoot()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var go = HumanRig(out var anim, out var avatar, applyRootMotion: true, humanScale: 2f);
            var clip = HumanClip(1f);
            var g = PlayableGraph.Create("human-job-vel");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var cp = AnimationClipPlayable.Create(g, clip);
                cp.SetApplyFootIK(false);
                var job = AnimationScriptPlayable.Create(g, new ReadWriteVelocityJob
                {
                    Write = true,
                    WriteVel = new Vector3(3f, 0f, 0f),
                    WriteAng = new Vector3(0f, 0.4f, 0f),
                }, 1);
                job.SetProcessInputs(false);
                job.ConnectInput(0, cp, 0, 1f);
                AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(job);
                g.Evaluate(0f);
                g.Evaluate(0.25f);
                // SetProcessInputs(false) starts at zero velocity, job writes vel=3 -> delta = 3 * 0.25 * humanScale(2) = 1.5.
                Near.Equal(Vector3.zero, ReadWriteVelocityJob.SeenRootVel, 1e-5f);
                Near.Equal(new Vector3(3f, 0f, 0f), ReadWriteVelocityJob.SeenAnimVel, 1e-4f);
                Near.Equal(1.5f, anim.deltaPosition.x, 1e-4f);
                Near.Equal(0.4f, anim.angularVelocity.y, 1e-4f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void HumanoidControllerUnderMixerAndMultipleOutputsBlendMotion()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var go = HumanRig(out var anim, out var avatar, applyRootMotion: true);
            var clipA = HumanClip(4f);
            var clipB = HumanClip(-2f);
            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var state = ctrl.layers[0].stateMachine.AddState("MoveA");
            state.motion = clipA;
            ctrl.layers[0].stateMachine.defaultState = state;

            var g = PlayableGraph.Create("human-ctrl-mixer-two-out");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var acp = AnimatorControllerPlayable.Create(g, ctrl);
                var cpB = AnimationClipPlayable.Create(g, clipB);
                cpB.SetApplyFootIK(false);
                var mixer = AnimationMixerPlayable.Create(g, 2);
                g.Connect(acp, 0, mixer, 0); mixer.SetInputWeight(0, 0.5f);
                g.Connect(cpB, 0, mixer, 1); mixer.SetInputWeight(1, 0.5f);
                var out0 = AnimationPlayableOutput.Create(g, "Out0", anim);
                out0.SetSourcePlayable(mixer);
                out0.SetWeight(1f);

                var cpC = AnimationClipPlayable.Create(g, clipA);
                cpC.SetApplyFootIK(false);
                var out1 = AnimationPlayableOutput.Create(g, "Out1", anim);
                out1.SetSourcePlayable(cpC);
                out1.SetWeight(0.5f);

                g.Evaluate(0f);
                g.Evaluate(0.25f);
                // out0: 0.5*(+1.0) + 0.5*(-0.5) = +0.25; out1 (+1.0) blended at weight 0.5 -> lerp(0.25, 1.0, 0.5) = 0.625.
                Near.Equal(0.625f, anim.deltaPosition.x, 1e-4f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(ctrl);
                Object.DestroyImmediate(clipA);
                Object.DestroyImmediate(clipB);
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsFallbackForM2DDefaultsAndExtendedHumanGraphs()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var g = PlayableGraph.Create("unmeasured-m2d");
            try
            {
                var m2d = AnimationMotionXToDeltaPlayable.Create(g);
                Assert.False(m2d.IsAbsoluteMotion());
            }
            finally { g.Destroy(); }
        }

        [Fact]
        public void GenericOnlyOffsetGraphOnHumanoidKeepsLoudDiagnosticAndRootCurves()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            const string diagnostic = "Animator root motion of composed playable graph outputs on humanoid avatars";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == diagnostic).Value;

            var go = HumanRig(out var anim, out var avatar, applyRootMotion: true);
            var clip = GenericRootClip(Vector3.zero, new Vector3(4f, 0f, 0f));
            var g = PlayableGraph.Create("generic-offset-on-human");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var off = AnimationOffsetPlayable.Create(g, Vector3.zero, Quaternion.identity, 1);
                g.Connect(AnimationClipPlayable.Create(g, clip), 0, off, 0);
                off.SetInputWeight(0, 1f);
                AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(off);
                int before = Hits();
                g.Evaluate(0f);
                g.Evaluate(0.25f);
                Assert.True(Hits() > before);
                Near.Equal(new Vector3(1f, 0f, 0f), go.transform.position, 1e-4f);
                Near.Equal(Vector3.zero, anim.deltaPosition, 1e-5f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void OffsetOverEulerClipWithQuaternionAlsoBoundAppliesOffsetWithoutRootMotion()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var go = GenericRig(out var anim, applyRootMotion: false);
            var quatClip = new AnimationClip();
            quatClip.SetCurve("", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 1f));
            var eulerClip = GenericRootClip(Vector3.zero, new Vector3(2f, 0f, 0f), 10f, 50f);
            var g = PlayableGraph.Create("offset-euler-and-quat-bound");
            g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var off = AnimationOffsetPlayable.Create(g, Vector3.zero, Quaternion.Euler(0f, 90f, 0f), 1);
                g.Connect(AnimationClipPlayable.Create(g, eulerClip), 0, off, 0);
                off.SetInputWeight(0, 1f);
                var mixer = AnimationMixerPlayable.Create(g, 2);
                g.Connect(AnimationClipPlayable.Create(g, quatClip), 0, mixer, 0); mixer.SetInputWeight(0, 0f);
                g.Connect(off, 0, mixer, 1); mixer.SetInputWeight(1, 1f);
                AnimationPlayableOutput.Create(g, "Out", anim).SetSourcePlayable(mixer);
                g.Evaluate(0f);
                g.Evaluate(0.25f); // Euler yaw=20 deg + offset 90 deg = 110 deg.
                Assert.True(Quaternion.Angle(Quaternion.Euler(0f, 110f, 0f), go.transform.localRotation) < 0.05f);
            }
            finally
            {
                g.Destroy();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(quatClip);
                Object.DestroyImmediate(eulerClip);
            }
        }

        [Fact]
        public void MotionXToDeltaDisconnectedAndAdditiveReferencePassStayClean()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            const string notComputed = "Animator root motion of this playable graph output";
            int Hits() => Stubs.HitReport().FirstOrDefault(hit => hit.Key == notComputed).Value;

            // Disconnected MotionXToDelta produces zero motion without warning.
            var go1 = GenericRig(out var anim1, applyRootMotion: true);
            var g1 = PlayableGraph.Create("m2d-disconnected");
            g1.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var m2d = AnimationMotionXToDeltaPlayable.Create(g1);
                AnimationPlayableOutput.Create(g1, "Out", anim1).SetSourcePlayable(m2d);
                int before = Hits();
                g1.Evaluate(0f);
                g1.Evaluate(0.25f);
                Assert.Equal(before, Hits());
                Near.Equal(Vector3.zero, anim1.deltaPosition, 1e-5f);
            }
            finally
            {
                g1.Destroy();
                Object.DestroyImmediate(go1);
            }

            // MotionXToDelta in an additive layer does not corrupt previous state on reference pass.
            var go2 = GenericRig(out var anim2, applyRootMotion: true);
            var clip = GenericRootClip(Vector3.zero, new Vector3(4f, 0f, 0f));
            var g2 = PlayableGraph.Create("m2d-additive-ref");
            g2.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                var m2d = AnimationMotionXToDeltaPlayable.Create(g2);
                m2d.SetAbsoluteMotion(false);
                g2.Connect(AnimationClipPlayable.Create(g2, clip), 0, m2d, 0);
                m2d.SetInputWeight(0, 1f);
                var lm = AnimationLayerMixerPlayable.Create(g2, 2);
                g2.Connect(AnimationClipPlayable.Create(g2, clip), 0, lm, 0); lm.SetInputWeight(0, 1f);
                g2.Connect(m2d, 0, lm, 1); lm.SetInputWeight(1, 0.5f);
                lm.SetLayerAdditive(1, true);
                AnimationPlayableOutput.Create(g2, "Out", anim2).SetSourcePlayable(lm);
                g2.Evaluate(0f);
                g2.Evaluate(0.25f);
                g2.Evaluate(0.25f);
                // Re-wire m2d directly as base layer and verify relative state wasn't reset to t=0.
                lm.SetLayerAdditive(1, false);
                lm.SetInputWeight(0, 0f);
                lm.SetInputWeight(1, 1f);
                g2.Evaluate(0.25f); // 0.5 -> 0.75: delta = +1.0 (not +3.0 from t=0!)
                Near.Equal(1f, anim2.deltaPosition.x, 1e-4f);
            }
            finally
            {
                g2.Destroy();
                Object.DestroyImmediate(go2);
                Object.DestroyImmediate(clip);
            }
        }
    }
}
