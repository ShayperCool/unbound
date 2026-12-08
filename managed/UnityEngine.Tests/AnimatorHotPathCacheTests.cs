using System;
using System.Collections.Generic;
using System.Diagnostics;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using UnityEditor.Animations;
using UnityEngine.Animations;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    public enum AnimTestIntEnum { Zero = 0, One = 1, Two = 2, Five = 5 }
    public enum AnimTestUIntEnum : uint { A = 0u, B = 7u, C = 42u }

    public sealed class AnimTestNestedClass
    {
        public float Value;
    }

    public sealed class AnimHotPathFieldsBehaviour : MonoBehaviour
    {
        public float FloatVal = 1.5f;
        public double DoubleVal = 2.5;
        public bool BoolVal;
        public int IntVal = 3;
        [DiscreteEvaluation] public int DiscreteIntVal;
        public AnimTestIntEnum EnumVal = AnimTestIntEnum.One;
        public AnimTestUIntEnum UIntEnumVal = AnimTestUIntEnum.A;
        public Color Tint = new Color(0.1f, 0.2f, 0.3f, 1f);
        public Vector3 Offset = new Vector3(1f, 2f, 3f);
        public AnimTestNestedClass Nested = new AnimTestNestedClass { Value = 4f };
        public Transform RefTarget;
        public int AppliedCount;

        void OnDidApplyAnimationProperties() => AppliedCount++;
    }

    public sealed class AnimHotPathEventReceiver : MonoBehaviour
    {
        public int HitCount;
        public float LastFloat;
        public int LastInt;
        public string LastString;

        void OnAnimPing(float value)
        {
            HitCount++;
            LastFloat = value;
        }

        void OnAnimStep(int value)
        {
            HitCount++;
            LastInt = value;
        }

        void OnAnimLabel(string label)
        {
            HitCount++;
            LastString = label;
        }

        void OnAnimNoArg() => HitCount++;
    }

    public sealed class AnimHotPathReentrantProbe : MonoBehaviour
    {
        public Animator TargetAnimator;
        public RectTransform SiblingRect;
        public int CanvasCalls;
        public int RectCalls;
        public int InvisibleCalls;
        public int SpriteCalls;

        void OnCanvasGroupChanged()
        {
            CanvasCalls++;
            if (SiblingRect != null) SiblingRect.anchoredPosition = new Vector2(SiblingRect.anchoredPosition.x, 77f);
            if (TargetAnimator != null && CanvasCalls == 1) TargetAnimator.Update(0f);
        }

        void OnRectTransformDimensionsChange()
        {
            RectCalls++;
            if (TargetAnimator != null && RectCalls == 1) TargetAnimator.Update(0f);
        }

        void OnBecameInvisible()
        {
            InvisibleCalls++;
            if (TargetAnimator != null && InvisibleCalls == 1) TargetAnimator.Update(0f);
        }

        public void OnSpriteChanged(SpriteRenderer sr)
        {
            SpriteCalls++;
            if (TargetAnimator != null && SpriteCalls == 1) TargetAnimator.Update(0f);
        }
    }

    [Collection("Animation")]
    public sealed class AnimatorHotPathCacheTests
    {
        readonly ITestOutputHelper m_Output;

        public AnimatorHotPathCacheTests(ITestOutputHelper output) => m_Output = output;

        static int Bits(float v) => BitConverter.SingleToInt32Bits(v);

        static void AssertBitExact(float expected, float actual, string context)
        {
            if (float.IsNaN(expected))
            {
                Assert.True(float.IsNaN(actual), $"{context}: expected NaN, got {actual}");
                return;
            }
            Assert.True(Bits(expected) == Bits(actual),
                $"{context}: expected {expected:R} (0x{Bits(expected):X8}), got {actual:R} (0x{Bits(actual):X8})");
        }

        static AnimatorController MakeSingleStateController(AnimationClip clip, bool writeDefaults = true, bool loop = false)
        {
            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var state = ctrl.layers[0].stateMachine.AddState("Play");
            state.motion = clip;
            state.writeDefaultValues = writeDefaults;
            ctrl.layers[0].stateMachine.defaultState = state;
            if (clip != null) clip.m_LoopTime = loop;
            return ctrl;
        }

        // ------------------------------------------------------------------ 1. Curve evaluation bit-exact parity

        [Fact]
        public void HintedClipCurveMatchesUnhintedBitExactAcrossAllModesAndAccessPatterns()
        {
            var curves = new (string Name, AnimationCurve Curve)[]
            {
                ("Constant", AnimationCurve.Constant(0f, 2f, 3.25f)),
                ("ConstantNegZero", new AnimationCurve(new Keyframe(0f, -0.0f, 0f, 0f), new Keyframe(1f, -0.0f, 0f, 0f), new Keyframe(2f, -0.0f, 0f, 0f))),
                ("SingleKey", new AnimationCurve(new Keyframe(0.5f, 7.5f))),
                ("Linear", AnimationCurve.Linear(0f, -2f, 2f, 10f)),
                ("HermiteMultiKey", new AnimationCurve(
                    new Keyframe(0.0f, 0.0f, 0f, 2.5f),
                    new Keyframe(0.4f, 1.2f, -1.0f, 3.0f),
                    new Keyframe(1.1f, -0.5f, 0.5f, -2.0f),
                    new Keyframe(1.7f, 2.0f, 4.0f, 0.0f),
                    new Keyframe(2.0f, 0.25f, -1.5f, 0.0f))),
                ("SteppedPosAndNegInf", new AnimationCurve(
                    new Keyframe(0.0f, 1.0f, 0f, float.PositiveInfinity),
                    new Keyframe(0.5f, 2.0f, float.PositiveInfinity, float.NegativeInfinity),
                    new Keyframe(1.0f, 3.0f, float.NegativeInfinity, 0f),
                    new Keyframe(2.0f, 4.0f, 0f, 0f))),
                ("WeightedTangents", new AnimationCurve(
                    new Keyframe(0.0f, 0.0f, 0f, 1.5f, 0.3f, 0.8f),
                    new Keyframe(0.8f, 2.5f, -0.5f, 2.0f, 0.2f, 0.6f),
                    new Keyframe(2.0f, -1.0f, 0.5f, 0f, 0.5f, 0.3f))),
                ("DuplicateTimes", new AnimationCurve(
                    new Keyframe(0.0f, 0.0f, 0f, 1f),
                    new Keyframe(0.5f, 1.0f, 1f, 0f),
                    new Keyframe(0.5f, 5.0f, 0f, 2f),
                    new Keyframe(0.5f, 9.0f, 2f, 1f),
                    new Keyframe(1.5f, 10.0f, 1f, 0f))),
                ("SubMinSegmentLength", new AnimationCurve(
                    new Keyframe(0.0f, 0.0f, 0f, 1f),
                    new Keyframe(5e-5f, 0.5f, 1f, 1f),
                    new Keyframe(1.0f, 2.0f, 1f, 0f))),
                ("LoopWrap", new AnimationCurve(
                    new Keyframe(0.2f, 1.0f, 0f, 2f),
                    new Keyframe(0.7f, 3.0f, -1f, 1f),
                    new Keyframe(1.2f, 1.0f, 2f, 0f))
                { preWrapMode = WrapMode.Loop, postWrapMode = WrapMode.Loop }),
                ("PingPongWrap", new AnimationCurve(
                    new Keyframe(0.2f, 0.0f, 0f, 1f),
                    new Keyframe(0.9f, 4.0f, 0f, 0f),
                    new Keyframe(1.5f, 2.0f, -1f, 0f))
                { preWrapMode = WrapMode.PingPong, postWrapMode = WrapMode.PingPong }),
                ("SameTimeTwoKeys", new AnimationCurve(
                    new Keyframe(0.5f, 1.0f),
                    new Keyframe(0.5f, 2.0f))),
            };

            // Build time sequences: forward, reverse, loop wrap, random scrubbing, exact boundaries, NaN/Inf.
            var samples = new List<float>();
            for (int i = -10; i <= 110; i++) samples.Add(i * 0.025f);
            for (int i = 110; i >= -10; i--) samples.Add(i * 0.025f);
            // Loop wrap pattern
            for (int cycle = 0; cycle < 3; cycle++)
                for (int i = 0; i <= 40; i++) samples.Add(i * 0.05f);
            // Exact keys and boundaries + scrubbing
            samples.AddRange(new[] { 0f, 0.5f, 0.5f, 2f, 0.2f, 1.2f, 1.5f, -5f, 10f, 5e-5f, 0.4f, 1.1f, 1.7f, float.NaN, float.PositiveInfinity, float.NegativeInfinity });
            var rng = new System.Random(12345);
            for (int i = 0; i < 200; i++) samples.Add((float)(rng.NextDouble() * 4.0 - 1.0));

            foreach (var (name, curve) in curves)
            {
                var clipCurve = new ClipCurve { Curve = curve };
                int hint = 0;
                int steppedHint = 0;
                for (int i = 0; i < samples.Count; i++)
                {
                    float t = samples[i];
                    float expected = clipCurve.Evaluate(t);
                    float actual = clipCurve.Evaluate(t, ref hint);
                    AssertBitExact(expected, actual, $"{name}[{i}] t={t:R}");

                    float expectedStepped = clipCurve.EvaluateStepped(t);
                    float actualStepped = clipCurve.EvaluateStepped(t, ref steppedHint);
                    AssertBitExact(expectedStepped, actualStepped, $"{name}.Stepped[{i}] t={t:R}");
                }
            }
        }

        [Fact]
        public void HintedSampledCurveAndObjectCurveMatchUnhintedBitExact()
        {
            var streamed = new SampledCurve
            {
                Times = new[] { -float.MaxValue, 0.0f, 0.5f, 0.5f, 1.25f, float.PositiveInfinity },
                Coefficients = new[]
                {
                    0f, 0f, 0f, 1.0f,
                    0.5f, -1.0f, 2.0f, 1.0f,
                    0f, 0f, 0f, 2.5f,
                    -0.25f, 0.75f, -0.5f, 3.0f,
                    0.1f, 0.2f, 0.3f, 4.0f,
                    0f, 0f, 0f, 5.0f,
                },
            };
            var objA = new GameObject("A");
            var objB = new GameObject("B");
            var objC = new GameObject("C");
            try
            {
                var objCurve = new ClipObjectCurve
                {
                    Times = new[] { 0.0f, 0.3f, 0.3f, 0.8f, 1.5f },
                    Values = new Object[] { objA, objB, objC, objA, objB },
                };
                var times = new[] { -1f, 0f, 0.1f, 0.3f, 0.49f, 0.5f, 0.6f, 0.8f, 1.25f, 1.5f, 2.5f, 0.8f, 0.3f, 0.0f, -0.5f, float.NaN };
                int sHint = 0, oHint = 0;
                foreach (float t in times)
                {
                    AssertBitExact(streamed.Evaluate(t), streamed.Evaluate(t, ref sHint), $"Streamed t={t:R}");
                    Assert.Same(objCurve.Evaluate(t), objCurve.Evaluate(t, ref oHint));
                }
            }
            finally
            {
                Object.DestroyImmediate(objA);
                Object.DestroyImmediate(objB);
                Object.DestroyImmediate(objC);
            }
        }

        [Fact]
        public void CompiledSamplePlanMatchesSlowPathBitExact()
        {
            var root = new GameObject("PlanParityRoot");
            var boneA = new GameObject("BoneA");
            var boneB = new GameObject("BoneB");
            boneA.transform.SetParent(root.transform, false);
            boneB.transform.SetParent(root.transform, false);
            var fields = root.AddComponent<AnimHotPathFieldsBehaviour>();

            var clip = new AnimationClip { m_LoopTime = true };
            // Shared-times Vec3 position
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, -1f, 1f, 3f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 2f, 1f, -4f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f));
            // Shared-times Quaternion rotation
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Linear(0f, 0f, 1f, 0.5f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Linear(0f, 0f, 1f, 0.5f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Linear(0f, 0f, 1f, 0.5f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 0.8660254f));
            // Constant scale
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalScale.x", AnimationCurve.Constant(0f, 1f, 2f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalScale.y", AnimationCurve.Constant(0f, 1f, 2f));
            clip.SetCurve("BoneA", typeof(Transform), "m_LocalScale.z", AnimationCurve.Constant(0f, 1f, 2f));
            // Non-shared-times Quaternion on BoneB (different key counts)
            clip.SetCurve("BoneB", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Linear(0f, 0.1f, 1f, 0.4f));
            clip.SetCurve("BoneB", typeof(Transform), "m_LocalRotation.y", new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(0.5f, 0.3f), new Keyframe(1f, 0.1f)));
            clip.SetCurve("BoneB", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("BoneB", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 0.9f));
            // Discrete field (stepped) + float field
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "DiscreteIntVal", new AnimationCurve(
                new Keyframe(0f, BitConverter.Int32BitsToSingle(10)),
                new Keyframe(0.5f, BitConverter.Int32BitsToSingle(20)),
                new Keyframe(1f, BitConverter.Int32BitsToSingle(30))));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "FloatVal", new AnimationCurve(
                new Keyframe(0f, 1f, 0f, 2f),
                new Keyframe(0.4f, 3f, -1f, 1f),
                new Keyframe(1f, 0f, 0f, 0f)));
            clip.Compile();

            try
            {
                var bindings = new AnimationBindings(root);
                var bound = bindings.Bind(clip);
                Assert.True(bound.GetSamplePlan().CanUseFastPath);
                var allTrueMask = new bool[bindings.FloatCount];
                Array.Fill(allTrueMask, true);

                var fastPose = new AnimationPose();
                var slowPose = new AnimationPose();
                var times = new[] { -0.25f, 0f, 0.125f, 0.4f, 0.5f, 0.75f, 1.0f, 1.5f, 0.25f, float.NaN };
                foreach (float t in times)
                {
                    fastPose.Reset(bindings.FloatCount, bindings.ObjectCount);
                    slowPose.Reset(bindings.FloatCount, bindings.ObjectCount);
                    ClipSampling.Sample(bound, t, 1f, fastPose);
                    ClipSampling.Sample(bound, t, 1f, slowPose, mask: allTrueMask);
                    for (int c = 0; c < bindings.FloatCount; c++)
                    {
                        AssertBitExact(slowPose.Value[c], fastPose.Value[c], $"UnitFast Value[{c}] t={t:R}");
                        AssertBitExact(slowPose.Weight[c], fastPose.Weight[c], $"UnitFast Weight[{c}] t={t:R}");
                    }

                    // Weighted accumulation parity (non-empty pose)
                    ClipSampling.Sample(bound, t * 0.5f, 0.35f, fastPose);
                    ClipSampling.Sample(bound, t * 0.5f, 0.35f, slowPose, mask: allTrueMask);
                    for (int c = 0; c < bindings.FloatCount; c++)
                    {
                        AssertBitExact(slowPose.Value[c], fastPose.Value[c], $"Weighted Value[{c}] t={t:R}");
                        AssertBitExact(slowPose.Weight[c], fastPose.Weight[c], $"Weighted Weight[{c}] t={t:R}");
                    }
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void LayerBlendingOverrideAdditiveAndWriteDefaultsOffPreserveSemantics()
        {
            var root = new GameObject("LayerRoot");
            var boneA = new GameObject("BoneA");
            var boneB = new GameObject("BoneB");
            boneA.transform.SetParent(root.transform, false);
            boneB.transform.SetParent(root.transform, false);
            boneA.transform.localPosition = new Vector3(1f, 2f, 3f);
            boneB.transform.localPosition = new Vector3(4f, 5f, 6f);

            var baseClip = new AnimationClip { m_LoopTime = true };
            baseClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 10f));
            baseClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, 2f));
            baseClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 3f));
            baseClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 4f));
            baseClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, 20f));
            baseClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 6f));

            var ovrClip = new AnimationClip { m_LoopTime = true };
            ovrClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 30f));
            ovrClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, 2f));
            ovrClip.SetCurve("BoneA", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 3f));

            var addClip = new AnimationClip { m_LoopTime = true };
            addClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 0f));
            addClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 6f));
            addClip.SetCurve("BoneB", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 0f));

            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            ctrl.AddLayer("Override");
            ctrl.AddLayer("Additive");
            var layers = ctrl.layers;
            layers[1].defaultWeight = 0.5f;
            layers[1].blendingMode = AnimatorLayerBlendingMode.Override;
            layers[2].defaultWeight = 1.0f;
            layers[2].blendingMode = AnimatorLayerBlendingMode.Additive;
            ctrl.layers = layers;

            var sBase = ctrl.layers[0].stateMachine.AddState("BaseState");
            sBase.motion = baseClip;
            sBase.writeDefaultValues = false;
            var sHold = ctrl.layers[0].stateMachine.AddState("HoldEmpty");
            sHold.motion = null;
            sHold.writeDefaultValues = false;
            ctrl.layers[0].stateMachine.defaultState = sBase;

            var sOvr = ctrl.layers[1].stateMachine.AddState("OvrState");
            sOvr.motion = ovrClip;
            sOvr.writeDefaultValues = false;
            ctrl.layers[1].stateMachine.defaultState = sOvr;

            var sAdd = ctrl.layers[2].stateMachine.AddState("AddState");
            sAdd.motion = addClip;
            sAdd.writeDefaultValues = true;
            ctrl.layers[2].stateMachine.defaultState = sAdd;

            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.Update(0.5f);
                // BoneA.x: lerp(10, 30, 0.5) = 20; BoneB.y: 20 (kept by ovr layer) + 3 (additive) = 23
                Assert.InRange(boneA.transform.localPosition.x, 19.99f, 20.01f);
                Assert.InRange(boneB.transform.localPosition.y, 22.99f, 23.01f);
                Assert.InRange(boneB.transform.localPosition.z, 5.99f, 6.01f);

                // Transition base layer to empty holding state (writeDefaults = false): keeps last written base values.
                animator.Play("HoldEmpty", 0, 0f);
                animator.SetLayerWeight(1, 0f);
                animator.SetLayerWeight(2, 0f);
                animator.Update(0.1f);
                Assert.InRange(boneA.transform.localPosition.x, 9.99f, 10.01f);
                Assert.InRange(boneB.transform.localPosition.y, 19.99f, 20.01f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(baseClip);
                Object.DestroyImmediate(ovrClip);
                Object.DestroyImmediate(addClip);
                Object.DestroyImmediate(ctrl);
            }
        }

        // ------------------------------------------------------------------ 2. Invalidation: Rebind, reparent, destroy, clip edit

        [Fact]
        public void BindingCacheInvalidatesCleanlyOnReparentDestroyRebindAndClipEdit()
        {
            var root = new GameObject("Root");
            var childA = new GameObject("Bone");
            childA.transform.SetParent(root.transform, false);
            var holder = new GameObject("OtherParent");
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.Update(0.5f);
                Assert.InRange(childA.transform.localPosition.x, 4.99f, 5.01f);

                // Reparent Bone away and place a new Bone under root.
                childA.transform.SetParent(holder.transform, false);
                var childB = new GameObject("Bone");
                childB.transform.SetParent(root.transform, false);
                // Rebind re-resolves paths to the new hierarchy.
                animator.Rebind();
                animator.Update(0.25f);
                Assert.InRange(childB.transform.localPosition.x, 2.49f, 2.51f);

                // Destroy bound child: Animator updates cleanly without throwing.
                Object.DestroyImmediate(childB);
                animator.Update(0.1f);

                // Recreate child and edit clip curve + events (tests clip.m_Version and length cache invalidation).
                var childC = new GameObject("Bone");
                childC.transform.SetParent(root.transform, false);
                clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 20f));
                Assert.InRange(clip.length, 1.999f, 2.001f);
                clip.AddEvent(new AnimationEvent { time = 3.0f, functionName = "OnAnimNoArg" });
                Assert.InRange(clip.length, 2.999f, 3.001f);

                animator.Rebind();
                animator.Update(0.75f); // normalized 0.75 / 3.0 = 0.25 -> time = 0.75s -> value 7.5
                Assert.InRange(childC.transform.localPosition.x, 7.49f, 7.51f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(holder);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        // ------------------------------------------------------------------ 3. Compiled FieldGroup, MaterialPropertyBlock, Partial writes, Root motion, BlendTrees, Events

        [Fact]
        public void CompiledFieldGroupHandlesAllTypesNestedChainsNullsAndDomainReload()
        {
            var root = new GameObject("FieldsRoot");
            var refA = new GameObject("RefA");
            var fields = root.AddComponent<AnimHotPathFieldsBehaviour>();
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "FloatVal", AnimationCurve.Linear(0f, 0f, 1f, 10f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "DoubleVal", AnimationCurve.Linear(0f, 0f, 1f, 8f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "BoolVal", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "IntVal", AnimationCurve.Linear(0f, 0f, 1f, 5f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "EnumVal", AnimationCurve.Constant(0f, 1f, BitConverter.Int32BitsToSingle((int)AnimTestIntEnum.Five)));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "UIntEnumVal", AnimationCurve.Constant(0f, 1f, BitConverter.Int32BitsToSingle((int)AnimTestUIntEnum.C)));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "DiscreteIntVal", AnimationCurve.Constant(0f, 1f, BitConverter.Int32BitsToSingle(12345)));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "Tint.r", AnimationCurve.Linear(0f, 0f, 1f, 0.8f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "Tint.g", AnimationCurve.Constant(0f, 1f, 0.4f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "Offset.z", AnimationCurve.Linear(0f, 1f, 1f, 9f));
            clip.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "Nested.Value", AnimationCurve.Linear(0f, 0f, 1f, 20f));
            // Also test object reference field via FieldGroup (CompiledKind.Object).
            clip.m_ObjectCurves.Add(new ClipObjectCurve
            {
                Binding = CurveBinding.ForType("", "RefTarget", typeof(AnimHotPathFieldsBehaviour)),
                Times = new[] { 0f, 0.5f },
                Values = new Object[] { null, refA.transform },
            });
            clip.m_Version++;
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.Update(0.5f);

                Assert.InRange(fields.FloatVal, 4.99f, 5.01f);
                Assert.InRange(fields.DoubleVal, 3.99, 4.01);
                Assert.True(fields.BoolVal);
                Assert.Equal(3, fields.IntVal); // 2.5 rounds half-up to 3
                Assert.Equal(AnimTestIntEnum.Five, fields.EnumVal);
                Assert.Equal(AnimTestUIntEnum.C, fields.UIntEnumVal);
                Assert.Equal(12345, fields.DiscreteIntVal);
                Assert.InRange(fields.Tint.r, 0.39f, 0.41f);
                Assert.InRange(fields.Tint.g, 0.39f, 0.41f);
                Assert.InRange(fields.Tint.b, 0.29f, 0.31f); // untouched nested component preserved
                Assert.InRange(fields.Offset.x, 0.99f, 1.01f); // untouched component preserved
                Assert.InRange(fields.Offset.z, 4.99f, 5.01f);
                Assert.InRange(fields.Nested.Value, 9.99f, 10.01f);
                Assert.Same(refA.transform, fields.RefTarget);
                Assert.True(fields.AppliedCount >= 1);

                // Null intermediate reference class does not throw.
                fields.Nested = null;
                animator.Update(0.25f);
                Assert.InRange(fields.FloatVal, 7.49f, 7.51f);

                // Domain reload cache clear & recompile works cleanly (both float and object FieldGroup).
                fields.RefTarget = null;
                PoseWriter.ClearDomainCaches();
                animator.Rebind();
                animator.Update(0.5f);
                Assert.InRange(fields.FloatVal, 4.99f, 5.01f);
                Assert.Same(refA.transform, fields.RefTarget);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(refA);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void PartialTransformChannelWritePreservesUnanimatedAxes()
        {
            var root = new GameObject("PartialRoot");
            var child = new GameObject("Arm");
            child.transform.SetParent(root.transform, false);
            child.transform.localPosition = new Vector3(0f, 5f, 9f);
            var clip = new AnimationClip { m_LoopTime = true };
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("Arm", "m_LocalPosition.x", typeof(Transform)),
                Curve = AnimationCurve.Linear(0f, 0f, 1f, 4f),
            });
            clip.m_Version++;
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            float prevDt = Time.s_DeltaTime;
            Time.s_DeltaTime = 0.25f;
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                AnimationTestLoop.Tick();
                // Script modifies unanimated Y/Z between frames.
                child.transform.localPosition = new Vector3(child.transform.localPosition.x, 12f, -3f);
                AnimationTestLoop.Tick();
                Assert.InRange(child.transform.localPosition.x, 1.99f, 2.01f);
                Assert.InRange(child.transform.localPosition.y, 11.99f, 12.01f);
                Assert.InRange(child.transform.localPosition.z, -3.01f, -2.99f);
            }
            finally
            {
                Time.s_DeltaTime = prevDt;
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void MaterialPropertyBlockInPlaceWriteAndResetPreservesSemantics()
        {
            var root = new GameObject("MatRoot");
            var mr = root.AddComponent<MeshRenderer>();
            var clip = new AnimationClip { m_LoopTime = true };
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "material._Glossiness", typeof(MeshRenderer)),
                Curve = AnimationCurve.Linear(0f, 0.2f, 1f, 0.8f),
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "material._Color.r", typeof(MeshRenderer)),
                Curve = AnimationCurve.Constant(0f, 1f, 0.75f),
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "material._Color.a", typeof(MeshRenderer)),
                Curve = AnimationCurve.Linear(0f, 0.1f, 1f, 0.9f),
            });
            clip.m_Version++;
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.Update(0.5f);

                var read = new MaterialPropertyBlock();
                mr.GetPropertyBlock(read);
                Assert.InRange(read.GetFloat("_Glossiness"), 0.49f, 0.51f);
                var col = read.GetVector("_Color");
                Assert.InRange(col.x, 0.74f, 0.76f);
                Assert.InRange(col.w, 0.49f, 0.51f);

                // Clearing property block via SetPropertyBlock(null) and re-evaluating re-applies cleanly.
                mr.SetPropertyBlock(null);
                animator.Update(0.25f);
                mr.GetPropertyBlock(read);
                Assert.InRange(read.GetFloat("_Glossiness"), 0.64f, 0.66f);
                Assert.InRange(read.GetVector("_Color").x, 0.74f, 0.76f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void RootMotionFastSamplerMatchesFullClipSampling()
        {
            var root = new GameObject("RootMotionRig");
            for (int i = 0; i < 15; i++)
            {
                var b = new GameObject($"Bone{i}");
                b.transform.SetParent(root.transform, false);
            }
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 4f));
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Linear(0f, 0f, 1f, 0.70710677f));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Linear(0f, 1f, 1f, 0.70710677f));
            for (int i = 0; i < 15; i++)
                clip.SetCurve($"Bone{i}", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, i + 1f));
            try
            {
                var bindings = new AnimationBindings(root);
                var bound = bindings.Bind(clip);
                bindings.RootChannels(root.transform, out int pos, out int rot, out int euler);
                var pose = new AnimationPose();
                foreach (float t in new[] { 0f, 0.25f, 0.5f, 0.75f, 1f })
                {
                    pose.Reset(bindings.FloatCount, bindings.ObjectCount);
                    ClipSampling.Sample(bound, t, 1f, pose);
                    var (expPos, expRot) = AnimatorPlayer.SampleRootPose(pose, pos, rot, euler);
                    var (actPos, actRot) = ClipSampling.SampleRootPose(bound, t, pos, rot, euler, out bool hasPos, out bool hasRot);
                    Assert.True(hasPos);
                    Assert.True(hasRot);
                    AssertBitExact(expPos.x, actPos.x, $"pos.x t={t}");
                    AssertBitExact(expPos.y, actPos.y, $"pos.y t={t}");
                    AssertBitExact(expPos.z, actPos.z, $"pos.z t={t}");
                    AssertBitExact(expRot.x, actRot.x, $"rot.x t={t}");
                    AssertBitExact(expRot.y, actRot.y, $"rot.y t={t}");
                    AssertBitExact(expRot.z, actRot.z, $"rot.z t={t}");
                    AssertBitExact(expRot.w, actRot.w, $"rot.w t={t}");
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void AnimationEventsFireCorrectlyForwardReverseAndLooping()
        {
            var root = new GameObject("EventRoot");
            var receiver = root.AddComponent<AnimHotPathEventReceiver>();
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            clip.AddEvent(new AnimationEvent { time = 0.0f, functionName = "OnAnimNoArg" });
            clip.AddEvent(new AnimationEvent { time = 0.5f, functionName = "OnAnimPing", floatParameter = 42.5f });
            clip.AddEvent(new AnimationEvent { time = 0.8f, functionName = "OnAnimStep", intParameter = 9 });
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;

                animator.Update(0.25f); // fires t=0.0 (start)
                Assert.Equal(1, receiver.HitCount);
                animator.Update(0.10f); // 0.25 -> 0.35: no event
                Assert.Equal(1, receiver.HitCount);
                animator.Update(0.25f); // 0.35 -> 0.60: fires t=0.5
                Assert.Equal(2, receiver.HitCount);
                Assert.Equal(42.5f, receiver.LastFloat);
                animator.Update(0.50f); // 0.60 -> 1.10: fires t=0.8 and wrapped t=1.0 (0.0)
                Assert.Equal(4, receiver.HitCount);
                Assert.Equal(9, receiver.LastInt);

                // Reverse playback across 0.8
                animator.speed = -1f;
                animator.Update(0.40f); // 1.10 -> 0.70: crosses 1.0 and 0.8
                Assert.Equal(6, receiver.HitCount);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        // ------------------------------------------------------------------ 4. Zero steady-state GC allocations

        [Theory]
        [InlineData(BlendTreeType.Simple1D)]
        [InlineData(BlendTreeType.SimpleDirectional2D)]
        [InlineData(BlendTreeType.FreeformDirectional2D)]
        [InlineData(BlendTreeType.FreeformCartesian2D)]
        [InlineData(BlendTreeType.Direct)]
        public void SteadyStateBlendTreeFieldsEventsAndMaterialDoNotAllocate(BlendTreeType blendType)
        {
            const int Warmup = 300, Frames = 500;
            float prevDt = Time.s_DeltaTime;
            Time.s_DeltaTime = 0.001f; // small step so event at 0.9 doesn't cross during the measurement window

            var root = new GameObject("ZeroAllocRig");
            var child = new GameObject("Bone");
            child.transform.SetParent(root.transform, false);
            var fields = root.AddComponent<AnimHotPathFieldsBehaviour>();
            var receiver = root.AddComponent<AnimHotPathEventReceiver>();
            var mr = root.AddComponent<MeshRenderer>();

            var clipA = new AnimationClip { m_LoopTime = true };
            clipA.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 10f, 5f));
            clipA.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "FloatVal", AnimationCurve.Linear(0f, 0f, 10f, 5f));
            clipA.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "Tint.r", AnimationCurve.Linear(0f, 0f, 10f, 1f));
            clipA.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "IntVal", AnimationCurve.Linear(0f, 0f, 10f, 10f));
            clipA.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "BoolVal", AnimationCurve.Constant(0f, 10f, 1f));
            clipA.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "material._ConstantProp", typeof(MeshRenderer)),
                Curve = AnimationCurve.Constant(0f, 10f, 0.5f),
            });
            clipA.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "material._ConstantVec.x", typeof(MeshRenderer)),
                Curve = AnimationCurve.Constant(0f, 10f, 0.25f),
            });
            clipA.AddEvent(new AnimationEvent { time = 9.5f, functionName = "OnAnimPing", floatParameter = 1f });
            clipA.m_Version++;

            var clipB = new AnimationClip { m_LoopTime = true };
            clipB.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 10f, 10f, 15f));
            clipB.SetCurve("", typeof(AnimHotPathFieldsBehaviour), "FloatVal", AnimationCurve.Linear(0f, 2f, 10f, 8f));

            var ctrl = new AnimatorController();
            ctrl.AddParameter("X", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("Y", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("W0", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("W1", AnimatorControllerParameterType.Float);
            ctrl.AddLayer("Base");

            var tree = new BlendTree
            {
                blendType = blendType,
                blendParameter = "X",
                blendParameterY = "Y",
                useAutomaticThresholds = false,
            };
            tree.children = new[]
            {
                new ChildMotion { motion = clipB, threshold = 1f, position = new Vector2(1f, 0f), timeScale = 1f, directBlendParameter = "W0" },
                new ChildMotion { motion = clipA, threshold = 0f, position = new Vector2(0f, 1f), timeScale = 1f, directBlendParameter = "W1" },
                new ChildMotion { motion = clipA, threshold = 2f, position = Vector2.zero, timeScale = 1f, directBlendParameter = "W1" },
            };
            var state = ctrl.layers[0].stateMachine.AddState("Blend");
            state.motion = tree;
            state.writeDefaultValues = true;
            ctrl.layers[0].stateMachine.defaultState = state;

            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.SetFloat("X", 0.4f);
                animator.SetFloat("Y", 0.6f);
                animator.SetFloat("W0", 0.4f);
                animator.SetFloat("W1", 0.6f);

                for (int i = 0; i < Warmup; i++) AnimationTestLoop.Tick();

                long allocated = 0;
                for (int i = 0; i < Frames; i++)
                {
                    EmptyAllocationContext();
                    long before = GC.GetAllocatedBytesForCurrentThread();
                    AnimationTestLoop.Tick();
                    allocated += GC.GetAllocatedBytesForCurrentThread() - before;
                }
                Assert.True(allocated == 0, $"{blendType}: allocated {allocated} bytes over {Frames} frames ({allocated / (double)Frames:F1} B/f)");
                Assert.True(fields.FloatVal > 0f);
                Assert.Equal(0, receiver.HitCount);
            }
            finally
            {
                Time.s_DeltaTime = prevDt;
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clipA);
                Object.DestroyImmediate(clipB);
                Object.DestroyImmediate(tree);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void StringToHashAndSampleAnimationDoNotAllocate()
        {
            var root = new GameObject("SampleOnceRoot");
            var clip = new AnimationClip();
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 5f));
            try
            {
                // Verify ASCII and non-ASCII hash stability and zero allocation.
                int expectedAscii = Animator.StringToHash("Base Layer.Run");
                int expectedUtf8 = Animator.StringToHash("Layer_αβγ_🚀");
                Assert.NotEqual(0, expectedAscii);
                Assert.NotEqual(0, expectedUtf8);

                for (int i = 0; i < 100; i++)
                {
                    Animator.StringToHash("Base Layer.Run");
                    Animator.StringToHash("Layer_αβγ_🚀");
                    clip.SampleAnimation(root, 0.25f);
                }

                EmptyAllocationContext();
                long beforeHash = GC.GetAllocatedBytesForCurrentThread();
                int h1 = 0, h2 = 0;
                for (int i = 0; i < 1000; i++)
                {
                    h1 = Animator.StringToHash("Base Layer.Run");
                    h2 = Animator.StringToHash("Layer_αβγ_🚀");
                }
                long hashAlloc = GC.GetAllocatedBytesForCurrentThread() - beforeHash;
                Assert.Equal(0, hashAlloc);
                Assert.Equal(expectedAscii, h1);
                Assert.Equal(expectedUtf8, h2);

                EmptyAllocationContext();
                long beforeSample = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 200; i++) clip.SampleAnimation(root, (i % 100) * 0.01f);
                long sampleAlloc = GC.GetAllocatedBytesForCurrentThread() - beforeSample;
                Assert.Equal(0, sampleAlloc);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        // ------------------------------------------------------------------ 5. Synthetic Scale Benchmark (50 Animators x 30 bones x 10 curves)

        [Fact]
        public void SyntheticScaleBenchmark50Animators30Bones10Curves()
        {
            const int AnimatorCount = 50;
            const int BoneCount = 30;
            const int KeyCount = 16;
            const int WarmupFrames = 60;
            const int MeasureFrames = 100;

            float prevDt = Time.s_DeltaTime;
            Time.s_DeltaTime = 1f / 60f;

            var clip = new AnimationClip { m_LoopTime = true };
            var keysPos = new Keyframe[KeyCount];
            var keysRot = new Keyframe[KeyCount];
            var keysScale = new Keyframe[KeyCount];
            for (int k = 0; k < KeyCount; k++)
            {
                float t = k / (float)(KeyCount - 1);
                keysPos[k] = new Keyframe(t, MathF.Sin(t * MathF.PI * 2f) * 0.5f, 0.5f, 0.5f);
                keysRot[k] = new Keyframe(t, MathF.Cos(t * MathF.PI) * 0.25f, 0.1f, 0.1f);
                keysScale[k] = new Keyframe(t, 1f + 0.05f * MathF.Sin(t * MathF.PI), 0f, 0f);
            }
            var quatWKeys = new Keyframe[KeyCount];
            for (int k = 0; k < KeyCount; k++)
                quatWKeys[k] = new Keyframe(k / (float)(KeyCount - 1), 0.968f, 0f, 0f);

            for (int b = 0; b < BoneCount; b++)
            {
                string path = $"Bone_{b}";
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.x", new AnimationCurve(keysPos));
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.y", new AnimationCurve(keysPos));
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.z", new AnimationCurve(keysPos));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.x", new AnimationCurve(keysRot));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.y", new AnimationCurve(keysRot));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.z", new AnimationCurve(keysRot));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.w", new AnimationCurve(quatWKeys));
                clip.SetCurve(path, typeof(Transform), "m_LocalScale.x", new AnimationCurve(keysScale));
                clip.SetCurve(path, typeof(Transform), "m_LocalScale.y", new AnimationCurve(keysScale));
                clip.SetCurve(path, typeof(Transform), "m_LocalScale.z", new AnimationCurve(keysScale));
            }
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            var roots = new GameObject[AnimatorCount];
            try
            {
                for (int a = 0; a < AnimatorCount; a++)
                {
                    var root = new GameObject($"BenchAnimator_{a}");
                    for (int b = 0; b < BoneCount; b++)
                    {
                        var bone = new GameObject($"Bone_{b}");
                        bone.transform.SetParent(root.transform, false);
                    }
                    var anim = root.AddComponent<Animator>();
                    anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                    anim.runtimeAnimatorController = ctrl;
                    // Stagger playback phase across animators (exercises per-(Animator, Clip) cursor isolation).
                    anim.Play("Play", 0, (a / (float)AnimatorCount));
                    roots[a] = root;
                }

                for (int f = 0; f < WarmupFrames; f++) AnimationTestLoop.Tick();

                EmptyAllocationContext();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                long tickTicks = 0, moveTicks = 0, writeTicks = 0;
                for (int f = 0; f < MeasureFrames; f++)
                {
                    long t0 = Stopwatch.GetTimestamp();
                    AnimationSystem.TickAnimators(fixedStep: false);
                    long t1 = Stopwatch.GetTimestamp();
                    AnimationPhases.DeliverMovement();
                    long t2 = Stopwatch.GetTimestamp();
                    AnimationPhases.WritePoses();
                    long t3 = Stopwatch.GetTimestamp();
                    tickTicks += t1 - t0;
                    moveTicks += t2 - t1;
                    writeTicks += t3 - t2;
                }
                long totalAlloc = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

                double toMs = 1000.0 / Stopwatch.Frequency;
                double tickMs = (tickTicks * toMs) / MeasureFrames;
                double moveMs = (moveTicks * toMs) / MeasureFrames;
                double writeMs = (writeTicks * toMs) / MeasureFrames;
                double msPerFrame = tickMs + moveMs + writeMs;
                double allocPerFrame = totalAlloc / (double)MeasureFrames;
                m_Output.WriteLine($"[Synthetic 50x30x10 = 15,000 curves/f] avg={msPerFrame:F3} ms/f (tick={tickMs:F3}, move={moveMs:F3}, write={writeMs:F3}), alloc={allocPerFrame:F1} B/f ({totalAlloc} B over {MeasureFrames} frames)");
                Assert.Equal(0, totalAlloc);
                // Verify bones actually moved across frames (no wall-clock threshold to avoid CI/load flakes).
                Assert.NotEqual(Vector3.zero, roots[0].transform.GetChild(0).localPosition);
            }
            finally
            {
                Time.s_DeltaTime = prevDt;
                foreach (var r in roots) if (r != null) Object.DestroyImmediate(r);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        // ------------------------------------------------------------------ 6. Regression controls for cache invalidation & reentrancy

        [Fact]
        public void BlendTreeCacheInvalidatesWhenChildrenMutate()
        {
            var root = new GameObject("BlendMutateRoot");
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var clipA = new AnimationClip { m_LoopTime = true };
            clipA.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 0f));
            var clipB = new AnimationClip { m_LoopTime = true };
            clipB.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 10f));

            var ctrl = new AnimatorController();
            ctrl.AddParameter("X", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("Y", AnimatorControllerParameterType.Float);
            ctrl.AddLayer("Base");

            var tree1D = new BlendTree { blendType = BlendTreeType.Simple1D, blendParameter = "X", useAutomaticThresholds = false };
            tree1D.children = new[]
            {
                new ChildMotion { motion = clipA, threshold = 0f, timeScale = 1f },
                new ChildMotion { motion = clipB, threshold = 10f, timeScale = 1f },
            };
            var tree2D = new BlendTree { blendType = BlendTreeType.SimpleDirectional2D, blendParameter = "X", blendParameterY = "Y" };
            tree2D.children = new[]
            {
                new ChildMotion { motion = clipA, position = new Vector2(0f, 0f), timeScale = 1f },
                new ChildMotion { motion = clipB, position = new Vector2(1f, 0f), timeScale = 1f },
                new ChildMotion { motion = clipA, position = new Vector2(0f, 1f), timeScale = 1f },
            };
            var s1 = ctrl.layers[0].stateMachine.AddState("S1D");
            s1.motion = tree1D;
            var s2 = ctrl.layers[0].stateMachine.AddState("S2D");
            s2.motion = tree2D;
            ctrl.layers[0].stateMachine.defaultState = s1;

            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                animator.SetFloat("X", 5f);
                animator.Update(0.1f);
                Assert.InRange(bone.transform.localPosition.x, 4.99f, 5.01f); // 5 of [0..10] -> 50%

                // Mutate 1D threshold from 10 to 5: cached sorted thresholds must invalidate.
                tree1D.children = new[]
                {
                    new ChildMotion { motion = clipA, threshold = 0f, timeScale = 1f },
                    new ChildMotion { motion = clipB, threshold = 5f, timeScale = 1f },
                };
                // Re-apply parameter after controller graph recompilation restarts the player.
                animator.SetFloat("X", 5f);
                animator.Update(0.1f);
                Assert.InRange(bone.transform.localPosition.x, 9.99f, 10.01f); // 5 of [0..5] -> 100%

                // Switch to 2D SimpleDirectional and mutate direction position after warming cache.
                animator.Play("S2D", 0, 0f);
                animator.SetFloat("X", 1f);
                animator.SetFloat("Y", 0f);
                animator.Update(0.1f);
                Assert.InRange(bone.transform.localPosition.x, 9.99f, 10.01f);

                tree2D.children = new[]
                {
                    new ChildMotion { motion = clipA, position = new Vector2(0f, 0f), timeScale = 1f },
                    new ChildMotion { motion = clipB, position = new Vector2(2f, 0f), timeScale = 1f },
                    new ChildMotion { motion = clipA, position = new Vector2(0f, 1f), timeScale = 1f },
                };
                animator.Play("S2D", 0, 0f);
                animator.SetFloat("X", 1f);
                animator.SetFloat("Y", 0f);
                animator.Update(0.1f);
                Assert.InRange(bone.transform.localPosition.x, 4.99f, 5.01f); // (1,0) halfway to (2,0) -> 50%
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clipA);
                Object.DestroyImmediate(clipB);
                Object.DestroyImmediate(tree1D);
                Object.DestroyImmediate(tree2D);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void BodyMotionPoseInvalidatesWhenClipCurvesChange()
        {
            var clip = new AnimationClip { m_LoopTime = false };
            clip.SetCurve("", typeof(Animator), "RootT.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            clip.SetCurve("", typeof(Animator), "RootT.y", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Animator), "RootT.z", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Animator), "RootQ.x", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Animator), "RootQ.y", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Animator), "RootQ.z", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("", typeof(Animator), "RootQ.w", AnimationCurve.Constant(0f, 1f, 1f));
            try
            {
                var (p1, _) = clip.BodyMotionPose(0.5f);
                Assert.InRange(p1.x, 0.99f, 1.01f);

                // Bake XZ into pose (LoopBlendPositionXZ with KeepOriginalPositionXZ = false bakes StartRootX = 4):
                // BodyMotionPose must refresh HumanClipMotion instead of reading stale m_HumanClipMotion.
                clip.SetCurve("", typeof(Animator), "RootT.x", AnimationCurve.Linear(0f, 4f, 1f, 10f));
                clip.m_LoopBlendPositionXZ = true;
                clip.m_KeepOriginalPositionXZ = false;
                clip.m_Version++;
                var (p2, _) = clip.BodyMotionPose(0.5f);
                // With baked XZ at StartRootX (4), MotionX returns BakedT.x = 4 instead of live t.x = 7.
                Assert.InRange(p2.x, 3.99f, 4.01f);
            }
            finally
            {
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void WriteSingleLayerDirectPreservesUntouchedAxesOnRootDuringCull()
        {
            var root = new GameObject("CullRoot", typeof(RectTransform));
            var rt = root.GetComponent<RectTransform>();
            rt.anchoredPosition = new Vector2(1f, 42f);
            var cg = root.AddComponent<CanvasGroup>();
            cg.alpha = 1f;

            var clip = new AnimationClip { m_LoopTime = true };
            // Partial RectTransform write on root (only x animated, y=42 untouched) + CanvasGroup (marks HasReentrantGroups=true).
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_AnchoredPosition.x", typeof(RectTransform)),
                Curve = AnimationCurve.Constant(0f, 1f, 15f),
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_Alpha", typeof(CanvasGroup)),
                Curve = AnimationCurve.Constant(0f, 1f, 0.5f),
            });
            clip.m_Version++;
            try
            {
                var bindings = new AnimationBindings(root);
                var bound = bindings.Bind(clip);
                Assert.True(bindings.GetWritePlan().HasReentrantGroups);
                var pose = new AnimationPose();
                pose.Reset(bindings.FloatCount, bindings.ObjectCount);
                ClipSampling.Sample(bound, 0f, 1f, pose);
                var layers = new[] { new LayerPose { AnimationPose = pose, Weight = 1f } };

                // skipTransforms: true with rootDuringCull = rt must still snapshot rt's untouched y axis before writing!
                PoseWriter.WriteLayers(bindings, layers, 1, skipTransforms: true, rootDuringCull: rt);
                Assert.InRange(rt.anchoredPosition.x, 14.99f, 15.01f);
                Assert.InRange(rt.anchoredPosition.y, 41.99f, 42.01f);
                Assert.InRange(cg.alpha, 0.49f, 0.51f);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void ReentrantCallbacksFromCanvasRectRendererAndSpriteAreMarkedReentrantAndPreserveSnapshots()
        {
            var root = new GameObject("ReentrantRoot", typeof(RectTransform));
            var sibling = new GameObject("Sibling", typeof(RectTransform));
            sibling.transform.SetParent(root.transform, false);
            var siblingRt = sibling.GetComponent<RectTransform>();
            siblingRt.anchoredPosition = new Vector2(2f, 11f);

            var cg = root.AddComponent<CanvasGroup>();
            var sr = root.AddComponent<SpriteRenderer>();
            var probe = root.AddComponent<AnimHotPathReentrantProbe>();
            probe.SiblingRect = siblingRt;
            sr.RegisterSpriteChangeCallback(probe.OnSpriteChanged);

            var tex = new Texture2D(4, 4);
            var sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));

            var clip = new AnimationClip { m_LoopTime = true };
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_Alpha", typeof(CanvasGroup)),
                Curve = AnimationCurve.Linear(0f, 0.2f, 1f, 0.8f),
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("Sibling", "m_AnchoredPosition.x", typeof(RectTransform)),
                Curve = AnimationCurve.Constant(0f, 1f, 25f),
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_Enabled", typeof(SpriteRenderer)),
                Curve = AnimationCurve.Constant(0f, 1f, 0f),
            });
            clip.m_ObjectCurves.Add(new ClipObjectCurve
            {
                Binding = CurveBinding.ForType("", "m_Sprite", typeof(SpriteRenderer)),
                Times = new[] { 0f },
                Values = new Object[] { sprite },
            });
            clip.m_Version++;
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            float prevDt = Time.s_DeltaTime;
            Time.s_DeltaTime = 0.25f;
            try
            {
                var animator = root.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = ctrl;
                probe.TargetAnimator = animator;

                // Each callback-bearing group individually must mark HasReentrantGroups = true.
                var cgBindings = new AnimationBindings(root);
                cgBindings.BindChannel(CurveBinding.ForType("", "m_Alpha", typeof(CanvasGroup)), false);
                Assert.True(cgBindings.GetWritePlan().HasReentrantGroups);

                var rtBindings = new AnimationBindings(root);
                rtBindings.BindChannel(CurveBinding.ForType("Sibling", "m_AnchoredPosition.x", typeof(RectTransform)), false);
                Assert.True(rtBindings.GetWritePlan().HasReentrantGroups);

                var renBindings = new AnimationBindings(root);
                renBindings.BindChannel(CurveBinding.ForType("", "m_Enabled", typeof(SpriteRenderer)), false);
                Assert.True(renBindings.GetWritePlan().HasReentrantGroups);

                var sprBindings = new AnimationBindings(root);
                sprBindings.BindChannel(CurveBinding.ForType("", "m_Sprite", typeof(SpriteRenderer)), true);
                Assert.True(sprBindings.GetWritePlan().HasReentrantGroups);

                // Run full split-phase tick: CanvasGroup callback mutates Sibling.y to 77 and calls Animator.Update(0).
                // Pre-write snapshot must preserve Sibling.y = 11 when Sibling.x is written!
                AnimationTestLoop.Tick();
                Assert.True(probe.CanvasCalls >= 1);
                Assert.True(probe.SpriteCalls >= 1);
                Assert.InRange(siblingRt.anchoredPosition.x, 24.99f, 25.01f);
                Assert.InRange(siblingRt.anchoredPosition.y, 10.99f, 11.01f);
            }
            finally
            {
                Time.s_DeltaTime = prevDt;
                sr.UnregisterSpriteChangeCallback(probe.OnSpriteChanged);
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void AnimationPoseResetClearsKeepFillRestTailAfterShrinkAndRegrow()
        {
            var pose = new AnimationPose();
            pose.Reset(8, 0);
            pose.Keep[6] = 1f;
            pose.Fill[7] = 1f;
            pose.Rest[5] = 1f;
            pose.HasKeepFillRest = true;

            // Shrink to 4, then regrow to 8: tail [4..8) must have been cleared.
            pose.Reset(4, 0);
            Assert.False(pose.HasKeepFillRest);
            pose.Reset(8, 0);
            Assert.Equal(0f, pose.Keep[6]);
            Assert.Equal(0f, pose.Fill[7]);
            Assert.Equal(0f, pose.Rest[5]);
        }

        [Fact]
        public void BlendShapeGroupInvalidatesCachedMissAfterClearAndReAddSameCount()
        {
            var go = new GameObject("BlendShapeGo");
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            var mesh = new Mesh();
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            var delta = new[] { Vector3.up, Vector3.up, Vector3.up };
            mesh.AddBlendShapeFrame("OldShape", 100f, delta, null, null);
            smr.sharedMesh = mesh;
            try
            {
                var group = new BlendShapeGroup(smr, "NewShape");
                var buf = new float[1];
                // Miss while mesh has 1 shape ("OldShape").
                group.Read(buf, 0);
                Assert.Equal(0f, buf[0]);

                // Replace with same count (1) but different name ("NewShape").
                mesh.ClearBlendShapes();
                mesh.AddBlendShapeFrame("NewShape", 100f, delta, null, null);
                buf[0] = 65f;
                Assert.True(group.Write(buf, 0));
                Assert.InRange(smr.GetBlendShapeWeight(0), 64.99f, 65.01f);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
            }
        }
    }
}
