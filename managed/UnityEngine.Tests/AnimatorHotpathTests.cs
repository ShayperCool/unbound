using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using UnityEditor.Animations;
using UnityEngine.Animations;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    public sealed class AnimLifecycleCounterBehaviour : MonoBehaviour
    {
        public int EnableCount;
        public int DisableCount;

        void OnEnable() => EnableCount++;
        void OnDisable() => DisableCount++;
    }

    public sealed class AnimLegacyEventCounter : MonoBehaviour
    {
        public int Count;
        public void OnLegacyPing() => Count++;
    }

    [Collection("Animation")]
    public sealed class AnimatorHotpathTests
    {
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

        static AnimatorController MakeSingleStateController(AnimationClip clip, bool writeDefaults = true, bool loop = true)
        {
            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var state = ctrl.layers[0].stateMachine.AddState("Idle");
            state.motion = clip;
            state.writeDefaultValues = writeDefaults;
            ctrl.layers[0].stateMachine.defaultState = state;
            if (clip != null) clip.m_LoopTime = loop;
            return ctrl;
        }

        // ------------------------------------------------------------------ 1. Zero-allocation steady state

        [Fact]
        public void AnimatorSteadyStateUpdateZeroAllocAcrossTransformUiMaterialAndParameterCurves()
        {
            var root = new GameObject("SteadyAnimRoot");
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var uiChild = new GameObject("Panel", typeof(RectTransform));
            uiChild.transform.SetParent(root.transform, false);
            var cg = uiChild.AddComponent<CanvasGroup>();
            var toggleChild = new GameObject("Toggle");
            toggleChild.transform.SetParent(root.transform, false);
            var toggleBehaviour = toggleChild.AddComponent<AnimLifecycleCounterBehaviour>();
            var spriteChild = new GameObject("Sprite");
            spriteChild.transform.SetParent(root.transform, false);
            var sr = spriteChild.AddComponent<SpriteRenderer>();
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/AnimHotpath\" { Properties { _Glossiness (\"G\", Float) = 0.5 _Color (\"C\", Color) = (1,1,1,1) } SubShader { Pass { } } }");
            var mat = new Material(shader);
            mat.SetFloat("_Glossiness", 0.5f);
            mat.SetColor("_Color", Color.white);
            sr.sharedMaterial = mat;

            var clip = new AnimationClip { m_LoopTime = true };
            // Animated + constant Transform curves
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.y", new AnimationCurve(new Keyframe(0f, 1.5f)));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, -3f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Constant(0f, 1f, 0.1f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Constant(0f, 1f, 0.2f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0.3f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 0.9f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalScale.x", AnimationCurve.Constant(0f, 1f, 1f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalScale.y", AnimationCurve.Constant(0f, 1f, 1f));
            clip.SetCurve("Bone", typeof(Transform), "m_LocalScale.z", AnimationCurve.Constant(0f, 1f, 1f));
            // RectTransform + CanvasGroup + GameObject active + Behaviour enabled + SpriteRenderer + Material
            clip.SetCurve("Panel", typeof(RectTransform), "m_AnchoredPosition.x", AnimationCurve.Constant(0f, 1f, 12f));
            clip.SetCurve("Panel", typeof(RectTransform), "m_AnchoredPosition.y", AnimationCurve.Constant(0f, 1f, 24f));
            clip.SetCurve("Panel", typeof(CanvasGroup), "m_Alpha", AnimationCurve.Constant(0f, 1f, 0.75f));
            clip.SetCurve("Panel", typeof(CanvasGroup), "m_Interactable", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("Toggle", typeof(GameObject), "m_IsActive", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("Toggle", typeof(AnimLifecycleCounterBehaviour), "m_Enabled", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("Sprite", typeof(SpriteRenderer), "m_Color.r", AnimationCurve.Constant(0f, 1f, 0.8f));
            clip.SetCurve("Sprite", typeof(SpriteRenderer), "m_FlipX", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("Sprite", typeof(SpriteRenderer), "m_SortingOrder", AnimationCurve.Constant(0f, 1f, 2.2f));
            clip.SetCurve("Sprite", typeof(SpriteRenderer), "material._Glossiness", AnimationCurve.Constant(0f, 1f, 0.25f));
            clip.SetCurve("Sprite", typeof(SpriteRenderer), "material._Color.r", AnimationCurve.Constant(0f, 1f, 0.5f));
            // Animator parameter curve
            clip.SetCurve("", typeof(Animator), "CurveParam", AnimationCurve.Linear(0f, 0f, 1f, 5f));

            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            ctrl.AddParameter("CurveParam", AnimatorControllerParameterType.Float);

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;

                for (int i = 0; i < 10; i++) anim.Update(0.016f);

                bool allControlled = true;
                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 120; i++)
                {
                    anim.Update(0.016f);
                    allControlled &= anim.IsParameterControlledByCurve("CurveParam");
                }
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0, allocated);
                Assert.True(allControlled);
                Assert.Equal(1.5f, bone.transform.localPosition.y);
                Assert.Equal(2, sr.sortingOrder);
                Assert.True(cg.interactable);
                Assert.True(toggleBehaviour.enabled);
                Assert.True(toggleChild.activeSelf);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void LegacyAnimationSampleAndStepZeroAllocOnSteadyState()
        {
            var root = new GameObject("LegacyAnimRoot");
            var child = new GameObject("Child");
            child.transform.SetParent(root.transform, false);
            var counter = root.AddComponent<AnimLegacyEventCounter>();

            var clip = new AnimationClip { legacy = true, wrapMode = WrapMode.Loop };
            clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 4f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", new AnimationCurve(new Keyframe(0f, 2f)));
            clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 3f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Linear(0f, 0f, 1f, 0.5f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 1f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalScale.x", AnimationCurve.Constant(0f, 1f, 1f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalScale.y", AnimationCurve.Constant(0f, 1f, 1f));
            clip.SetCurve("Child", typeof(Transform), "m_LocalScale.z", AnimationCurve.Constant(0f, 1f, 1f));
            clip.AddEvent(new AnimationEvent { time = 0.5f, functionName = nameof(AnimLegacyEventCounter.OnLegacyPing) });

            try
            {
                var anim = root.AddComponent<Animation>();
                anim.cullingType = AnimationCullingType.AlwaysAnimate;
                anim.AddClip(clip, "Walk");
                anim.Play("Walk");

                // Warm up past multiple clip loops so event dispatch, invoker caches, and tiered JIT are warm.
                for (int i = 0; i < 200; i++)
                {
                    anim.Step(0.016f);
                    anim.Sample();
                }
                int countBefore = counter.Count;
                Assert.True(countBefore >= 2);

                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 120; i++)
                {
                    anim.Step(0.016f);
                    anim.Sample();
                }
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0, allocated);
                Assert.True(counter.Count > countBefore);
                Assert.Equal(2f, child.transform.localPosition.y);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void AnimatorParameterAccessorsAndCurveControlQueriesZeroAlloc()
        {
            var root = new GameObject("ParamQueryRoot");
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("", typeof(Animator), "Driven", AnimationCurve.Constant(0f, 1f, 3.5f));
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            ctrl.AddParameter("Speed", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("Grounded", AnimatorControllerParameterType.Bool);
            ctrl.AddParameter("Combo", AnimatorControllerParameterType.Int);
            ctrl.AddParameter("Driven", AnimatorControllerParameterType.Float);

            int speedId = Animator.StringToHash("Speed");
            int groundedId = Animator.StringToHash("Grounded");
            int comboId = Animator.StringToHash("Combo");
            int drivenId = Animator.StringToHash("Driven");

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.016f);

                // Warm up
                anim.SetFloat("Speed", 1.5f);
                anim.SetFloat(speedId, 1.5f);
                anim.SetBool("Grounded", true);
                anim.SetBool(groundedId, true);
                anim.SetInteger("Combo", 2);
                anim.SetInteger(comboId, 2);
                _ = anim.IsParameterControlledByCurve("Driven");
                _ = anim.IsParameterControlledByCurve(drivenId);
                _ = anim.IsParameterControlledByCurve("Speed");

                float sumF = 0f;
                int sumI = 0;
                int trueBools = 0;
                int drivenHits = 0;
                int speedHits = 0;

                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 1000; i++)
                {
                    anim.SetFloat("Speed", 1.5f);
                    anim.SetFloat(speedId, 1.5f);
                    anim.SetBool("Grounded", true);
                    anim.SetBool(groundedId, true);
                    anim.SetInteger("Combo", 2);
                    anim.SetInteger(comboId, 2);
                    sumF += anim.GetFloat(speedId);
                    if (anim.GetBool(groundedId)) trueBools++;
                    sumI += anim.GetInteger(comboId);
                    if (anim.IsParameterControlledByCurve("Driven")) drivenHits++;
                    if (anim.IsParameterControlledByCurve(drivenId)) drivenHits++;
                    if (anim.IsParameterControlledByCurve("Speed")) speedHits++;
                }
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0, allocated);
                Assert.Equal(1500f, sumF);
                Assert.Equal(1000, trueBools);
                Assert.Equal(2000, sumI);
                Assert.Equal(2000, drivenHits);
                Assert.Equal(0, speedHits);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        // ------------------------------------------------------------------ 2. Bit-exact no-op write guards & positive controls

        [Fact]
        public void ConstantCurvesDoNotSpuriouslyDirtyTransformRectTransformBoolOrEulerTargets()
        {
            var root = new GameObject("NoOpDirtyRoot");
            var trsNode = new GameObject("TrsNode");
            trsNode.transform.SetParent(root.transform, false);
            var eulerNode = new GameObject("EulerNode");
            eulerNode.transform.SetParent(root.transform, false);
            var rectNode = new GameObject("RectNode", typeof(RectTransform));
            rectNode.transform.SetParent(root.transform, false);
            var canvas = rectNode.AddComponent<Canvas>();
            var rt = rectNode.GetComponent<RectTransform>();
            var cg = rectNode.AddComponent<CanvasGroup>();
            var activeNode = new GameObject("ActiveNode");
            activeNode.transform.SetParent(root.transform, false);
            var life = activeNode.AddComponent<AnimLifecycleCounterBehaviour>();
            var sr = activeNode.AddComponent<SpriteRenderer>();

            var clip = new AnimationClip { m_LoopTime = true };
            // Non-unit quaternion whose standard normalization and horizontal-add normalization differ by 1 ULP:
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 1.25f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Constant(0f, 1f, -2.5f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalPosition.z", AnimationCurve.Constant(0f, 1f, 3.75f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Constant(0f, 1f, 0.123456f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Constant(0f, 1f, 0.234567f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0.345678f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 0.891234f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalScale.x", AnimationCurve.Constant(0f, 1f, 1.5f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalScale.y", AnimationCurve.Constant(0f, 1f, 2.0f));
            clip.SetCurve("TrsNode", typeof(Transform), "m_LocalScale.z", AnimationCurve.Constant(0f, 1f, 0.5f));

            // Non-canonical Euler angles (360 and -90 degrees):
            clip.m_Curves.Add(new ClipCurve { Binding = CurveBinding.ForType("EulerNode", "localEulerAnglesRaw.x", typeof(Transform)), Curve = AnimationCurve.Constant(0f, 1f, 0f) });
            clip.m_Curves.Add(new ClipCurve { Binding = CurveBinding.ForType("EulerNode", "localEulerAnglesRaw.y", typeof(Transform)), Curve = AnimationCurve.Constant(0f, 1f, 360f) });
            clip.m_Curves.Add(new ClipCurve { Binding = CurveBinding.ForType("EulerNode", "localEulerAnglesRaw.z", typeof(Transform)), Curve = AnimationCurve.Constant(0f, 1f, -90f) });

            // RectTransform + CanvasGroup + blended non-0/1 bools + rounded int sortingOrder:
            clip.SetCurve("RectNode", typeof(RectTransform), "m_AnchoredPosition.x", AnimationCurve.Constant(0f, 1f, 10f));
            clip.SetCurve("RectNode", typeof(RectTransform), "m_AnchoredPosition.y", AnimationCurve.Constant(0f, 1f, -20f));
            clip.SetCurve("RectNode", typeof(RectTransform), "m_SizeDelta.x", AnimationCurve.Constant(0f, 1f, 120f));
            clip.SetCurve("RectNode", typeof(RectTransform), "m_SizeDelta.y", AnimationCurve.Constant(0f, 1f, 40f));
            clip.SetCurve("RectNode", typeof(CanvasGroup), "m_Alpha", AnimationCurve.Constant(0f, 1f, 0.8f));
            clip.SetCurve("RectNode", typeof(CanvasGroup), "m_Interactable", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("ActiveNode", typeof(GameObject), "m_IsActive", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("ActiveNode", typeof(AnimLifecycleCounterBehaviour), "m_Enabled", AnimationCurve.Constant(0f, 1f, 0.5f));
            clip.SetCurve("ActiveNode", typeof(SpriteRenderer), "m_SortingOrder", AnimationCurve.Constant(0f, 1f, 3.2f));
            clip.m_Version++;

            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;

                // Initial frame applies values.
                anim.Update(0.016f);

                int trsVer = trsNode.transform.SyncedVersion;
                int eulerVer = eulerNode.transform.SyncedVersion;
                int rectVer = rt.SyncedVersion;
                int rectCanvasVer = canvas.m_RectVersion;
                int enables = life.EnableCount;
                int disables = life.DisableCount;

                // 60 steady-state frames must produce ZERO spurious dirty bumps or lifecycle toggles.
                for (int i = 0; i < 60; i++) anim.Update(0.016f);

                Assert.Equal(trsVer, trsNode.transform.SyncedVersion);
                Assert.Equal(eulerVer, eulerNode.transform.SyncedVersion);
                Assert.Equal(rectVer, rt.SyncedVersion);
                Assert.Equal(rectCanvasVer, canvas.m_RectVersion);
                Assert.Equal(enables, life.EnableCount);
                Assert.Equal(disables, life.DisableCount);
                Assert.Equal(3, sr.sortingOrder);
                Assert.True(cg.interactable);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void PositiveControlChangingCurvesUpdateValuesAndBumpDirtyVersions()
        {
            var root = new GameObject("PosControlRoot");
            var bone = new GameObject("Bone");
            bone.transform.SetParent(root.transform, false);
            var rectNode = new GameObject("Panel", typeof(RectTransform));
            rectNode.transform.SetParent(root.transform, false);
            var canvas = rectNode.AddComponent<Canvas>();
            var rt = rectNode.GetComponent<RectTransform>();

            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("Bone", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 10f));
            clip.SetCurve("Panel", typeof(RectTransform), "m_AnchoredPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 100f));

            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);
            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.01f);

                int prevBoneVer = bone.transform.SyncedVersion;
                int prevRectVer = canvas.m_RectVersion;
                float prevX = bone.transform.localPosition.x;
                float prevAnchoredX = rt.anchoredPosition.x;

                for (int i = 0; i < 10; i++)
                {
                    anim.Update(0.05f);
                    Assert.True(bone.transform.SyncedVersion > prevBoneVer, $"Frame {i}: expected bone SyncedVersion bump");
                    Assert.True(canvas.m_RectVersion > prevRectVer, $"Frame {i}: expected Canvas m_RectVersion bump");
                    Assert.True(bone.transform.localPosition.x > prevX);
                    Assert.True(rt.anchoredPosition.x > prevAnchoredX);
                    prevBoneVer = bone.transform.SyncedVersion;
                    prevRectVer = canvas.m_RectVersion;
                    prevX = bone.transform.localPosition.x;
                    prevAnchoredX = rt.anchoredPosition.x;
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void QuaternionSignFlipAndNegativeZeroArePreservedAndDoNotRedirtyWhenSteady()
        {
            var root = new GameObject("EdgeBitsRoot");
            var node = new GameObject("Node");
            node.transform.SetParent(root.transform, false);

            var clipA = new AnimationClip { m_LoopTime = true };
            clipA.SetCurve("Node", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 0f));
            clipA.SetCurve("Node", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Constant(0f, 1f, 0f));
            clipA.SetCurve("Node", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Constant(0f, 1f, 0f));
            clipA.SetCurve("Node", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0f));
            clipA.SetCurve("Node", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, 1f));

            var clipB = new AnimationClip { m_LoopTime = true };
            clipB.SetCurve("Node", typeof(Transform), "m_LocalPosition.x", new AnimationCurve(new Keyframe(0f, -0.0f)));
            clipB.SetCurve("Node", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Constant(0f, 1f, 0f));
            clipB.SetCurve("Node", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Constant(0f, 1f, 0f));
            clipB.SetCurve("Node", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0f));
            clipB.SetCurve("Node", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Constant(0f, 1f, -1f));

            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var stA = ctrl.layers[0].stateMachine.AddState("Pos");
            stA.motion = clipA;
            var stB = ctrl.layers[0].stateMachine.AddState("Neg");
            stB.motion = clipB;
            ctrl.layers[0].stateMachine.defaultState = stA;

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.016f);

                AssertBitExact(1f, node.transform.localRotation.w, "Initial +w");
                AssertBitExact(0f, node.transform.localPosition.x, "Initial +0");

                // Switch to negated quaternion & -0.0f position: must write once!
                anim.Play("Neg", 0, 0f);
                anim.Update(0.016f);
                AssertBitExact(-1f, node.transform.localRotation.w, "Flipped -w");

                int verAfterFlip = node.transform.SyncedVersion;
                for (int i = 0; i < 30; i++) anim.Update(0.016f);
                Assert.Equal(verAfterFlip, node.transform.SyncedVersion);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clipA);
                Object.DestroyImmediate(clipB);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void WriteDefaultsStillRestoresDefaultsAcrossStateTransitions()
        {
            var root = new GameObject("WriteDefaultsRoot");
            var child = new GameObject("Child");
            child.transform.SetParent(root.transform, false);
            child.transform.localPosition = new Vector3(1f, 2f, 3f);

            var clipMove = new AnimationClip { m_LoopTime = true };
            clipMove.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("Child", "m_LocalPosition.x", typeof(Transform)),
                Curve = AnimationCurve.Constant(0f, 1f, 9f),
            });
            clipMove.m_Version++;
            var clipIdle = new AnimationClip { m_LoopTime = true };
            clipIdle.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("Child", "m_LocalPosition.y", typeof(Transform)),
                Curve = AnimationCurve.Constant(0f, 1f, 2f),
            });
            clipIdle.m_Version++;

            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            var sMove = ctrl.layers[0].stateMachine.AddState("Move");
            sMove.motion = clipMove;
            sMove.writeDefaultValues = true;
            var sIdle = ctrl.layers[0].stateMachine.AddState("Idle");
            sIdle.motion = clipIdle;
            sIdle.writeDefaultValues = true;
            ctrl.layers[0].stateMachine.defaultState = sMove;

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.016f);
                Assert.Equal(9f, child.transform.localPosition.x);

                // Transition to Idle (does not animate x, writeDefaultValues=true): must restore default x=1.
                anim.Play("Idle", 0, 0f);
                anim.Update(0.016f);
                Assert.Equal(1f, child.transform.localPosition.x);

                // Subsequent idle frames must not spuriously dirty the transform.
                int ver = child.transform.SyncedVersion;
                for (int i = 0; i < 30; i++) anim.Update(0.016f);
                Assert.Equal(ver, child.transform.SyncedVersion);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clipMove);
                Object.DestroyImmediate(clipIdle);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void IdleConstraintsDoNotSpuriouslyDirtyTargetTransformAndMoveOnSourceChange()
        {
            var source = new GameObject("ConstraintSrc");
            source.transform.position = new Vector3(4f, 5f, 6f);
            source.transform.rotation = Quaternion.Euler(15f, 45f, 30f);
            source.transform.localScale = new Vector3(2f, 3f, 4f);

            var target = new GameObject("ConstraintDst");
            var pc = target.AddComponent<PositionConstraint>();
            pc.AddSource(new ConstraintSource { sourceTransform = source.transform, weight = 1f });
            pc.weight = 1f;
            pc.constraintActive = true;
            var rc = target.AddComponent<RotationConstraint>();
            rc.AddSource(new ConstraintSource { sourceTransform = source.transform, weight = 1f });
            rc.weight = 1f;
            rc.constraintActive = true;
            var sc = target.AddComponent<ScaleConstraint>();
            sc.AddSource(new ConstraintSource { sourceTransform = source.transform, weight = 1f });
            sc.weight = 1f;
            sc.constraintActive = true;

            try
            {
                ConstraintSystem.Update();
                int settledVer = target.transform.SyncedVersion;

                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 60; i++) ConstraintSystem.Update();
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

                Assert.Equal(0, allocated);
                Assert.Equal(settledVer, target.transform.SyncedVersion);

                // Positive control: moving source must dirty and update target.
                source.transform.position = new Vector3(10f, 5f, 6f);
                ConstraintSystem.Update();
                Assert.True(target.transform.SyncedVersion > settledVer);
                Assert.InRange(target.transform.position.x, 9.99f, 10.01f);
            }
            finally
            {
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(source);
            }
        }

        // ------------------------------------------------------------------ 3. Single-key & empty constant ops + legacy rawQuaternions parity

        [Fact]
        public void SingleKeyAndEmptyCurvesCompileToConstantOpsRegardlessOfWrapMode()
        {
            var root = new GameObject("SingleKeyRoot");
            var clip = new AnimationClip { m_LoopTime = true };
            var oneKeyLoop = new AnimationCurve(new Keyframe(0.5f, 4.25f))
            {
                preWrapMode = WrapMode.Loop,
                postWrapMode = WrapMode.PingPong,
            };
            var emptyCurve = new AnimationCurve();
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_LocalPosition.x", typeof(Transform)),
                Curve = oneKeyLoop,
            });
            clip.m_Curves.Add(new ClipCurve
            {
                Binding = CurveBinding.ForType("", "m_LocalPosition.y", typeof(Transform)),
                Curve = emptyCurve,
            });
            clip.m_Version++;

            try
            {
                var bindings = new AnimationBindings(root);
                var bound = bindings.Bind(clip);
                var plan = bound.GetSamplePlan();
                Assert.True(plan.CanUseFastPath);
                Assert.Equal(2, plan.Constants.Length);
                Assert.Empty(plan.Scalars);

                var pose = new AnimationPose();
                pose.Reset(bindings.FloatCount, bindings.ObjectCount);
                ClipSampling.Sample(bound, 0.75f, 1f, pose);
                AssertBitExact(4.25f, pose.Value[bound.Float[0]], "1-key constant");
                AssertBitExact(0f, pose.Value[bound.Float[1]], "0-key constant");
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void LegacyRawQuaternionsFastPathMatchesSlowPathBitExact()
        {
            var root = new GameObject("LegacyRawQuatRoot");
            var clip = new AnimationClip { legacy = true };
            // Unnormalized quaternion keyframes: rawQuaternions MUST NOT normalize before weighting!
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.x", AnimationCurve.Linear(0f, 0f, 1f, 0.4f));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.y", AnimationCurve.Linear(0f, 0.2f, 1f, 0.6f));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.z", AnimationCurve.Constant(0f, 1f, 0.1f));
            clip.SetCurve("", typeof(Transform), "m_LocalRotation.w", AnimationCurve.Linear(0f, 1.5f, 1f, 2.0f));

            try
            {
                var bindings = new AnimationBindings(root, curvesOnly: true);
                var bound = bindings.Bind(clip);
                var allTrueMask = new bool[bindings.FloatCount];
                Array.Fill(allTrueMask, true);

                var fastPose = new AnimationPose();
                var slowPose = new AnimationPose();
                float[] times = { 0f, 0.25f, 0.5f, 0.75f, 1f };
                float[] weights = { 1f, 0.5f };

                foreach (float w in weights)
                {
                    foreach (float t in times)
                    {
                        fastPose.Reset(bindings.FloatCount, bindings.ObjectCount);
                        slowPose.Reset(bindings.FloatCount, bindings.ObjectCount);

                        // Fast path (mask == null)
                        ClipSampling.Sample(bound, t, w, fastPose, mask: null, rawQuaternions: true);
                        // Slow path (mask != null forces non-fast path)
                        ClipSampling.Sample(bound, t, w, slowPose, mask: allTrueMask, rawQuaternions: true);

                        for (int c = 0; c < bindings.FloatCount; c++)
                        {
                            AssertBitExact(slowPose.Value[c], fastPose.Value[c], $"rawQuat w={w} t={t} ch={c} val");
                            AssertBitExact(slowPose.Weight[c], fastPose.Weight[c], $"rawQuat w={w} t={t} ch={c} wt");
                        }
                    }
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
            }
        }

        // ------------------------------------------------------------------ 4. Parameters, Triggers, Rebind, Culling & Domain Reload

        [Fact]
        public void SetTriggerIsNeverSuppressedAndParameterTransitionsWork()
        {
            var root = new GameObject("TriggerSemanticsRoot");
            var clipIdle = new AnimationClip { m_LoopTime = true };
            clipIdle.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 0f));
            var clipAttack = new AnimationClip { m_LoopTime = true };
            clipAttack.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 5f));

            var ctrl = new AnimatorController();
            ctrl.AddLayer("Base");
            ctrl.AddParameter("Go", AnimatorControllerParameterType.Trigger);
            ctrl.AddParameter("Speed", AnimatorControllerParameterType.Float);

            var sm = ctrl.layers[0].stateMachine;
            var sIdle = sm.AddState("Idle");
            sIdle.motion = clipIdle;
            var sAttack = sm.AddState("Attack");
            sAttack.motion = clipAttack;
            sm.defaultState = sIdle;

            var tGo = sIdle.AddTransition(sAttack);
            tGo.hasExitTime = false;
            tGo.duration = 0f;
            tGo.AddCondition(AnimatorConditionMode.If, 0f, "Go");

            var tBack = sAttack.AddTransition(sIdle);
            tBack.hasExitTime = false;
            tBack.duration = 0f;
            tBack.AddCondition(AnimatorConditionMode.Less, 0.5f, "Speed");

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.SetFloat("Speed", 1f);
                anim.Update(0.016f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("Idle"));

                // SetTrigger then ResetTrigger cancels transition
                anim.SetTrigger("Go");
                anim.ResetTrigger("Go");
                anim.Update(0.016f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("Idle"));

                // Repeated SetTrigger must fire transition
                anim.SetTrigger("Go");
                anim.SetTrigger("Go");
                anim.Update(0.016f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("Attack"));
                Assert.Equal(5f, root.transform.localPosition.x);

                // Same SetFloat is no-op (stays in Attack); changing SetFloat transitions back to Idle
                anim.SetFloat("Speed", 1f);
                anim.Update(0.016f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("Attack"));

                anim.SetFloat("Speed", 0f);
                anim.Update(0.016f);
                Assert.True(anim.GetCurrentAnimatorStateInfo(0).IsName("Idle"));
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clipIdle);
                Object.DestroyImmediate(clipAttack);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void RebindPicksUpNewlyAddedChildAndCullCompletelyIsZeroAlloc()
        {
            var root = new GameObject("RebindCullRoot");
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("LateChild", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 7f));
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.016f);

                // Add child dynamically and Rebind: must bind and write 7f.
                var lateChild = new GameObject("LateChild");
                lateChild.transform.SetParent(root.transform, false);
                anim.Rebind();
                anim.Update(0.016f);
                Assert.Equal(7f, lateChild.transform.localPosition.x);

                // Switch to CullCompletely (no visible renderers): 0 alloc and 0 transform writes.
                anim.cullingMode = AnimatorCullingMode.CullCompletely;
                int verBefore = lateChild.transform.SyncedVersion;
                anim.Update(0.016f);
                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 60; i++) anim.Update(0.016f);
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0, allocated);
                Assert.Equal(verBefore, lateChild.transform.SyncedVersion);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }

        [Fact]
        public void DomainReloadCacheClearDoesNotLeakOrBreakSubsequentZeroAllocTicks()
        {
            var root = new GameObject("DomainReloadAnimRoot");
            var clip = new AnimationClip { m_LoopTime = true };
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Constant(0f, 1f, 3f));
            var ctrl = MakeSingleStateController(clip, writeDefaults: true, loop: true);

            try
            {
                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                anim.Update(0.016f);

                PoseWriter.ClearDomainCaches();
                AnimatorHuman.ClearDomainCaches();

                anim.Update(0.016f);
                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 60; i++) anim.Update(0.016f);
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.Equal(0, allocated);
                Assert.Equal(3f, root.transform.localPosition.x);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(ctrl);
            }
        }
    }
}
