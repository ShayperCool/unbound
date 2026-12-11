using System;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using Unbound.Tests;
using UnityEditor.Animations;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Humanoid clips with explicit MotionT/MotionQ curves and partial motion curves on
    /// generic clips (matches the Unity 6000.0.71f1 Editor, tests/projects/humanmotionavatar).</summary>
    [Collection("Animation")]
    public sealed class HumanMotionCurvesTests
    {
        static GameObject BuildHumanRig(out Animator animator, out Avatar avatar)
        {
            var root = new GameObject("HumanMotionRig");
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

        static void AddCurve(AnimationClip clip, string attribute, AnimationCurve curve)
        {
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = new CurveBinding { Path = "", Attribute = attribute, ClassId = 95 },
                Curve = curve,
            });
            clip.m_Version++;
        }

        static AnimationClip BuildHumanoidClip(bool addMotionT, bool addMotionQ, bool addBody = true, bool mirror = false)
        {
            var clip = new AnimationClip { name = "MotionClip", m_Mirror = mirror };
            if (addBody)
            {
                AddCurve(clip, "RootT.x", AnimationCurve.Linear(0f, 0f, 1f, 0.2f));
                AddCurve(clip, "RootT.y", AnimationCurve.Linear(0f, 0.9f, 1f, 0.95f));
                AddCurve(clip, "RootT.z", AnimationCurve.Linear(0f, 0f, 1f, 0.5f));
                AddCurve(clip, "RootQ.x", AnimationCurve.Constant(0f, 1f, 0f));
                AddCurve(clip, "RootQ.y", AnimationCurve.Constant(0f, 1f, 0f));
                AddCurve(clip, "RootQ.z", AnimationCurve.Constant(0f, 1f, 0f));
                AddCurve(clip, "RootQ.w", AnimationCurve.Constant(0f, 1f, 1f));
                AddCurve(clip, "Spine Front-Back", AnimationCurve.Linear(0f, 0f, 1f, 0.25f));
            }
            if (addMotionT)
            {
                AddCurve(clip, "MotionT.x", AnimationCurve.Linear(0f, 0f, 1f, 1.0f));
                AddCurve(clip, "MotionT.y", AnimationCurve.Linear(0f, 0f, 1f, 0.4f));
                AddCurve(clip, "MotionT.z", AnimationCurve.Linear(0f, 0f, 1f, 2.0f));
            }
            if (addMotionQ)
            {
                // Non-yaw 3D rotation (pitch + yaw + roll) to verify motion curves do not clamp to yaw-only.
                var q0 = Quaternion.identity;
                var q1 = Quaternion.Euler(15f, 45f, -10f);
                AddCurve(clip, "MotionQ.x", AnimationCurve.Linear(0f, q0.x, 1f, q1.x));
                AddCurve(clip, "MotionQ.y", AnimationCurve.Linear(0f, q0.y, 1f, q1.y));
                AddCurve(clip, "MotionQ.z", AnimationCurve.Linear(0f, q0.z, 1f, q1.z));
                AddCurve(clip, "MotionQ.w", AnimationCurve.Linear(0f, q0.w, 1f, q1.w));
            }
            return clip;
        }

        static AnimatorController SingleStateController(AnimationClip clip)
        {
            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var state = ctrl.layers[0].stateMachine.AddState("Play");
            state.motion = clip;
            ctrl.layers[0].stateMachine.defaultState = state;
            return ctrl;
        }

        [Fact]
        public void HumanoidClipWithMotionCurvesApplies3DRootMotionAndLeavesGravityZero()
        {
            var root = BuildHumanRig(out var animator, out var avatar);
            var clip = BuildHumanoidClip(addMotionT: true, addMotionQ: true);
            var ctrl = SingleStateController(clip);
            try
            {
                Assert.True(clip.hasMotionCurves);
                Assert.True(clip.hasMotionFloatCurves);
                Assert.True(clip.hasRootCurves);
                Assert.True(clip.humanMotion);
                Assert.True(clip.averageSpeed.magnitude > 1f);
                Assert.True(Mathf.Abs(clip.averageAngularSpeed) > 0.1f);

                animator.runtimeAnimatorController = ctrl;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.5f);

                Assert.InRange(root.transform.position.x, 0.45f, 0.55f);
                Assert.InRange(root.transform.position.y, 0.15f, 0.25f);
                Assert.InRange(root.transform.position.z, 0.95f, 1.05f);
                // Pitch and roll must be preserved (not stripped to yaw-only).
                Assert.True(Mathf.Abs(root.transform.rotation.x) > 0.01f);
                Assert.True(Mathf.Abs(root.transform.rotation.z) > 0.01f);
                Assert.Equal(0.5f, animator.pivotWeight, 4);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void HumanoidClipWithMotionCurvesRespectsApplyRootMotionFalse()
        {
            var root = BuildHumanRig(out var animator, out var avatar);
            var clip = BuildHumanoidClip(addMotionT: true, addMotionQ: true);
            var ctrl = SingleStateController(clip);
            try
            {
                var startPos = new Vector3(2f, 1f, -3f);
                var startRot = Quaternion.Euler(0f, 30f, 0f);
                root.transform.SetPositionAndRotation(startPos, startRot);
                animator.applyRootMotion = false;
                animator.runtimeAnimatorController = ctrl;
                animator.Rebind();

                animator.Update(0f);
                animator.Update(0.4f);

                // Control: with applyRootMotion = false, the root transform does not move.
                Near.Equal(startPos, root.transform.position, 1e-5f);
                Near.Equal(startRot, root.transform.rotation, 1e-5f);
                Near.Equal(Vector3.zero, animator.deltaPosition, 1e-5f);
                Near.Equal(Quaternion.identity, animator.deltaRotation, 1e-5f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void PartialMotionCurvesWorkForTranslationOnlyAndRotationOnlyHumanoidClips()
        {
            var root = BuildHumanRig(out var animator, out var avatar);
            var tOnly = BuildHumanoidClip(addMotionT: true, addMotionQ: false);
            var qOnly = BuildHumanoidClip(addMotionT: false, addMotionQ: true);
            var ctrlT = SingleStateController(tOnly);
            var ctrlQ = SingleStateController(qOnly);
            try
            {
                Assert.True(tOnly.hasMotionCurves);
                Assert.True(qOnly.hasMotionCurves);
                Assert.Equal(0f, tOnly.averageAngularSpeed, 5);
                Near.Equal(Vector3.zero, qOnly.averageSpeed, 1e-5f);

                animator.runtimeAnimatorController = ctrlT;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.5f);
                Assert.InRange(root.transform.position.z, 0.95f, 1.05f);
                Near.Equal(Quaternion.identity, root.transform.rotation, 1e-5f);

                root.transform.SetPositionAndRotation(Vector3.zero, Quaternion.identity);
                animator.runtimeAnimatorController = ctrlQ;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.5f);
                Near.Equal(Vector3.zero, root.transform.position, 1e-5f);
                Assert.True(Quaternion.Angle(Quaternion.identity, root.transform.rotation) > 5f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(tOnly);
                Object.DestroyImmediate(qOnly);
                Object.DestroyImmediate(ctrlT);
                Object.DestroyImmediate(ctrlQ);
            }
        }

        [Fact]
        public void BakeFlagsZeroAverageSpeedWithoutAlteringMotionCurveRuntimeDelta()
        {
            var root = BuildHumanRig(out var animator, out var avatar);
            var plain = BuildHumanoidClip(addMotionT: true, addMotionQ: true);
            var baked = BuildHumanoidClip(addMotionT: true, addMotionQ: true);
            baked.m_LoopBlendPositionXZ = true;
            baked.m_LoopBlendPositionY = true;
            baked.m_LoopBlendOrientation = true;
            var ctrlPlain = SingleStateController(plain);
            var ctrlBaked = SingleStateController(baked);
            try
            {
                Near.Equal(Vector3.zero, baked.averageSpeed, 1e-5f);
                Assert.Equal(plain.averageAngularSpeed, baked.averageAngularSpeed, 4);

                animator.runtimeAnimatorController = ctrlPlain;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.4f);
                var plainPos = root.transform.position;
                var plainRot = root.transform.rotation;

                root.transform.SetPositionAndRotation(Vector3.zero, Quaternion.identity);
                animator.runtimeAnimatorController = ctrlBaked;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.4f);

                Near.Equal(plainPos, root.transform.position, 1e-4f);
                Near.Equal(plainRot, root.transform.rotation, 1e-4f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(plain);
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(ctrlPlain);
                Object.DestroyImmediate(ctrlBaked);
            }
        }

        [Fact]
        public void MirroredHumanoidMotionCurveFlipsXTranslationAndYawRoll()
        {
            var root = BuildHumanRig(out var animator, out var avatar);
            var normal = BuildHumanoidClip(addMotionT: true, addMotionQ: true, mirror: false);
            var mirrored = BuildHumanoidClip(addMotionT: true, addMotionQ: true, mirror: true);
            var ctrlN = SingleStateController(normal);
            var ctrlM = SingleStateController(mirrored);
            try
            {
                Assert.Equal(-normal.averageAngularSpeed, mirrored.averageAngularSpeed, 4);

                animator.runtimeAnimatorController = ctrlN;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.5f);
                var deltaN = animator.deltaPosition;
                var rotN = animator.deltaRotation;

                root.transform.SetPositionAndRotation(Vector3.zero, Quaternion.identity);
                animator.runtimeAnimatorController = ctrlM;
                animator.Rebind();
                animator.Update(0f);
                animator.Update(0.5f);
                var deltaM = animator.deltaPosition;
                var rotM = animator.deltaRotation;

                Assert.Equal(-deltaN.x, deltaM.x, 4);
                Assert.Equal(deltaN.y, deltaM.y, 4);
                Assert.Equal(deltaN.z, deltaM.z, 4);
                Assert.Equal(rotN.x, rotM.x, 4);
                Assert.Equal(-rotN.y, rotM.y, 4);
                Assert.Equal(-rotN.z, rotM.z, 4);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(normal);
                Object.DestroyImmediate(mirrored);
                Object.DestroyImmediate(ctrlN);
                Object.DestroyImmediate(ctrlM);
            }
        }

        [Fact]
        public void BlendingAndSamplingHumanoidMotionCurvesWorkWithoutError()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var root = BuildHumanRig(out var animator, out var avatar);
            var clipA = BuildHumanoidClip(addMotionT: true, addMotionQ: false);
            var clipB = BuildHumanoidClip(addMotionT: false, addMotionQ: false);
            var graph = PlayableGraph.Create("blend-motion");
            graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
            try
            {
                // SampleAnimation on a humanoid motion-curve clip does not throw.
                clipA.SampleAnimation(root, 0.25f);

                var mixer = AnimationMixerPlayable.Create(graph, 2);
                graph.Connect(AnimationClipPlayable.Create(graph, clipA), 0, mixer, 0);
                graph.Connect(AnimationClipPlayable.Create(graph, clipB), 0, mixer, 1);
                mixer.SetInputWeight(0, 0.5f);
                mixer.SetInputWeight(1, 0.5f);
                AnimationPlayableOutput.Create(graph, "out", animator).SetSourcePlayable(mixer);

                graph.Evaluate(0f);
                graph.Evaluate(0.5f);
                // clipA moves +2z, clipB moves +0.5z -> blended z delta is in between.
                Assert.InRange(root.transform.position.z, 0.3f, 1.0f);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(clipA);
                Object.DestroyImmediate(clipB);
            }
        }

        [Fact]
        public void GenericAnimatorAppliesPartialMotionTOnlyCurve()
        {
            var go = new GameObject("GenericPartialMotion");
            var anim = go.AddComponent<Animator>();
            anim.applyRootMotion = true;
            var clip = new AnimationClip { name = "GenericTOnly" };
            AddCurve(clip, "MotionT.x", AnimationCurve.Linear(0f, 0f, 1f, 1.0f));
            AddCurve(clip, "MotionT.y", AnimationCurve.Linear(0f, 0f, 1f, 0.2f));
            AddCurve(clip, "MotionT.z", AnimationCurve.Linear(0f, 0f, 1f, 2.0f));
            var ctrl = SingleStateController(clip);
            try
            {
                Assert.True(clip.hasMotionCurves);
                Assert.False(clip.humanMotion);
                anim.runtimeAnimatorController = ctrl;
                anim.Rebind();
                anim.Update(0f);
                anim.Update(0.5f);

                Near.Equal(new Vector3(0.5f, 0.1f, 1.0f), go.transform.position, 1e-4f);
                Near.Equal(Quaternion.identity, go.transform.rotation, 1e-5f);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }
    }
}
