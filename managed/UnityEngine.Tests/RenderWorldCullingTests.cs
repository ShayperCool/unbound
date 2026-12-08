using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using Unity.Collections;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public unsafe class RenderWorldCullingTests
    {
        [Fact]
        public void NativeRenderWorldStructLayoutsMatchRust()
        {
            Assert.Equal(16, Unsafe.SizeOf<NativePlane>());
            Assert.Equal(32, Unsafe.SizeOf<NativeLodParams>());
            Assert.Equal(16, Unsafe.SizeOf<NativeCullCounts>());
            Assert.Equal(16, Unsafe.SizeOf<BoundingSphere>());
            Assert.Equal(8, Unsafe.SizeOf<NativeCullingGroupEvent>());
            Assert.Equal(220, Unsafe.SizeOf<NativeSrpCullParams>());
            Assert.Equal(288, Unsafe.SizeOf<NativeBuiltinCullParams>());
            Assert.Equal(680, Unsafe.SizeOf<NativeShadowSplitCullParams>());
            Assert.Equal(604, Unsafe.SizeOf<NativeShadowCasterBoundsParams>());
            Assert.Equal(336, Unsafe.SizeOf<NativeBuiltinShadowCullParams>());
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void TransformBoundsToWorldMatchesManagedBitForBit(bool measured)
        {
            Assert.True(RenderWorldNative.HasNative);
            using (TestRelease.Pin(measured ? TestRelease.Measured : TestRelease.Unmeasured))
            {
                var rng = new System.Random(1337);
                for (int i = 0; i < 64; i++)
                {
                    var pos = new Vector3((float)(rng.NextDouble() * 40 - 20), (float)(rng.NextDouble() * 40 - 20), (float)(rng.NextDouble() * 40 - 20));
                    var rot = Quaternion.Normalize(new Quaternion(
                        (float)(rng.NextDouble() * 2 - 1),
                        (float)(rng.NextDouble() * 2 - 1),
                        (float)(rng.NextDouble() * 2 - 1),
                        (float)(rng.NextDouble() * 2 - 1)));
                    var scale = new Vector3(
                        i % 5 == 0 ? -(float)(rng.NextDouble() * 3 + 0.1) : (float)(rng.NextDouble() * 3 + 0.1),
                        (float)(rng.NextDouble() * 3 - 1.5),
                        i % 7 == 0 ? 0f : (float)(rng.NextDouble() * 3 + 0.1));
                    var mat = Matrix4x4.TRS(pos, rot, scale);
                    var local = new Bounds
                    {
                        center = new Vector3((float)(rng.NextDouble() * 6 - 3), (float)(rng.NextDouble() * 6 - 3), (float)(rng.NextDouble() * 6 - 3)),
                        extents = i % 9 == 0
                            ? Vector3.zero
                            : new Vector3((float)(rng.NextDouble() * 4), (float)(rng.NextDouble() * 4), (float)(rng.NextDouble() * 4)),
                    };
                    var expected = Renderer.TransformBoundsToWorld(local, mat);
                    Assert.True(RenderWorldNative.TryTransformBoundsToWorld(in local, in mat, measured, out var actual));
                    AssertBitEqual(expected.center, actual.center);
                    AssertBitEqual(expected.extents, actual.extents);
                }

                // Infinite unrelated column control (measured vs unmeasured behavior).
                var infMat = Matrix4x4.identity;
                infMat.m02 = float.PositiveInfinity;
                var infLocal = new Bounds { center = Vector3.zero, extents = new Vector3(1f, 2f, 3f) };
                var expInf = Renderer.TransformBoundsToWorld(infLocal, infMat);
                Assert.True(RenderWorldNative.TryTransformBoundsToWorld(in infLocal, in infMat, measured, out var actInf));
                AssertBitEqual(expInf.center, actInf.center);
                AssertBitEqual(expInf.extents, actInf.extents);
            }
        }

        [Fact]
        public void SrpCullingBvhPreservesOrderHandlesDynamicMutationsAndZeroSteadyStateAllocs()
        {
            Assert.True(RenderWorldNative.HasNative);
            var created = new List<GameObject>();
            var mesh = new Mesh();
            mesh.vertices = new[] { new Vector3(-0.5f, -0.5f, -0.5f), new Vector3(0.5f, 0.5f, 0.5f) };
            mesh.RecalculateBounds();
            try
            {
                const int count = 700; // > BVH_THRESHOLD (512)
                var renderers = new MeshRenderer[count];
                for (int i = 0; i < count; i++)
                {
                    var go = new GameObject($"RW_{i}");
                    created.Add(go);
                    go.transform.position = new Vector3((i % 25) * 2f - 24f, 0f, (i / 25) * 2f + 2f);
                    go.layer = i % 3;
                    var mf = go.AddComponent<MeshFilter>();
                    mf.sharedMesh = mesh;
                    renderers[i] = go.AddComponent<MeshRenderer>();
                }

                var camGo = new GameObject("RW_Cam");
                created.Add(camGo);
                camGo.transform.position = new Vector3(0f, 5f, -15f);
                camGo.transform.LookAt(new Vector3(0f, 0f, 20f));
                var cam = camGo.AddComponent<Camera>();
                cam.cullingMask = 1 << 0; // Layer 0 only
                Assert.True(cam.TryGetCullingParameters(out var cullParams));

                var id1 = Culling.Cull(ref cullParams);
                var data1 = Culling.Get(id1);
                Assert.True(data1.UsedNativeCull);
                Assert.NotEmpty(data1.Visible);
                int prevIdx = -1;
                foreach (var r in data1.Visible)
                {
                    Assert.Equal(0, r.gameObject.layer);
                    int idx = RenderRegistry.Renderers.IndexOf(r);
                    Assert.True(idx > prevIdx);
                    prevIdx = idx;
                }
                Culling.EndFrame();

                // Steady-state native cull allocates 0 B in RenderWorldNative.CullCameraSrp.
                var id2 = Culling.Cull(ref cullParams);
                Culling.EndFrame();
                GC.Collect();
                long before = GC.GetAllocatedBytesForCurrentThread();
                var id3 = Culling.Cull(ref cullParams);
                long after = GC.GetAllocatedBytesForCurrentThread();
                Culling.EndFrame();
                Assert.True(after - before <= 256, $"Expected near-zero steady-state SRP Cull allocs, got {after - before} B");

                // Dynamic layer change, transform reparent, bounds override, and disable controls.
                var target = renderers[0]; // layer 0
                target.gameObject.layer = 1;
                var id4 = Culling.Cull(ref cullParams);
                Assert.DoesNotContain(target, Culling.Get(id4).Visible);
                Culling.EndFrame();

                target.gameObject.layer = 0;
                target.bounds = new Bounds(new Vector3(0f, 0f, 10000f), Vector3.one);
                var id5 = Culling.Cull(ref cullParams);
                Assert.DoesNotContain(target, Culling.Get(id5).Visible);
                Culling.EndFrame();

                target.ResetBounds();
                var parentGo = new GameObject("RW_Parent");
                created.Add(parentGo);
                parentGo.transform.position = new Vector3(0f, 0f, 5f);
                target.transform.SetParent(parentGo.transform, worldPositionStays: false);
                target.transform.localPosition = Vector3.zero;
                var id6 = Culling.Cull(ref cullParams);
                Assert.Contains(target, Culling.Get(id6).Visible);
                Culling.EndFrame();
            }
            finally
            {
                for (int i = 0; i < created.Count; i++)
                    if (created[i] != null) UnityEngine.Object.DestroyImmediate(created[i]);
                UnityEngine.Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void CullingGroupNativeEvaluationAndZeroAllocSteadyState()
        {
            Assert.True(RenderWorldNative.HasNative);
            var camGo = new GameObject("CG_Cam");
            var group = new CullingGroup();
            try
            {
                camGo.transform.position = Vector3.zero;
                camGo.transform.rotation = Quaternion.identity;
                var cam = camGo.AddComponent<Camera>();
                cam.nearClipPlane = 0.5f;
                cam.farClipPlane = 100f;

                var spheres = new[]
                {
                    new BoundingSphere(new Vector3(0f, 0f, 5f), 1f),
                    new BoundingSphere(new Vector3(0f, 0f, 25f), 1f),
                    new BoundingSphere(new Vector3(0f, 0f, -20f), 1f),
                };
                group.targetCamera = cam;
                group.SetBoundingSpheres(spheres);
                group.SetBoundingDistances(new[] { 10f, 20f });
                group.SetDistanceReferencePoint(Vector3.zero);

                var events = new List<CullingGroupEvent>();
                group.onStateChanged = e => events.Add(e);

                CullingGroup.EvaluateForCamera(cam);
                Assert.True(group.IsVisible(0));
                Assert.Equal(0, group.GetDistance(0));
                Assert.False(group.IsVisible(1)); // Beyond last distance 20
                Assert.Equal(2, group.GetDistance(1));
                Assert.False(group.IsVisible(2)); // Behind camera
                Assert.Equal(3, events.Count);

                // Steady-state re-evaluation with no state change allocates 0 B.
                events.Clear();
                GC.Collect();
                long before = GC.GetAllocatedBytesForCurrentThread();
                CullingGroup.EvaluateForCamera(cam);
                long after = GC.GetAllocatedBytesForCurrentThread();
                Assert.Empty(events);
                Assert.Equal(0L, after - before);
            }
            finally
            {
                group.Dispose();
                UnityEngine.Object.DestroyImmediate(camGo);
            }
        }

        [Fact]
        public void ObjectDispatcherNativeTransformGatherControls()
        {
            Assert.True(RenderWorldNative.HasNative);
            var parentGo = new GameObject("OD_Parent");
            var childGo = new GameObject("OD_Child");
            var dispatcher = new ObjectDispatcher();
            try
            {
                parentGo.transform.position = new Vector3(10f, 2f, -3f);
                childGo.transform.SetParent(parentGo.transform, false);
                childGo.transform.localPosition = new Vector3(1f, 2f, 3f);
                childGo.AddComponent<MeshRenderer>();

                dispatcher.EnableTransformTracking<MeshRenderer>(ObjectDispatcher.TransformTrackingType.GlobalTRS);
                dispatcher.EnableTransformTracking<MeshRenderer>(ObjectDispatcher.TransformTrackingType.LocalTRS);
                dispatcher.EnableTransformTracking<MeshRenderer>(ObjectDispatcher.TransformTrackingType.Hierarchy);

                // Drain initial seed (checking initial parentID from Hierarchy).
                dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.GlobalTRS, Allocator.Temp).Dispose();
                dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.LocalTRS, Allocator.Temp).Dispose();
                var initialHierarchy = dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.Hierarchy, Allocator.Temp);
                try
                {
                    int childIdx = -1;
                    int childId = childGo.GetComponent<MeshRenderer>().GetInstanceID();
                    for (int i = 0; i < initialHierarchy.transformedID.Length; i++)
                    {
                        if (initialHierarchy.transformedID[i] == childId)
                        {
                            childIdx = i;
                            break;
                        }
                    }
                    Assert.True(childIdx >= 0);
                    Assert.Equal(parentGo.transform.GetInstanceID(), initialHierarchy.parentID[childIdx]);
                }
                finally
                {
                    initialHierarchy.Dispose();
                }

                // Mutate transform and verify native gathered values match managed Transform.
                childGo.transform.localPosition = new Vector3(4f, 5f, 6f);
                var globalData = dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.GlobalTRS, Allocator.Temp);
                var localData = dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.LocalTRS, Allocator.Temp);
                try
                {
                    Assert.Equal(1, globalData.transformedID.Length);
                    Assert.Equal(childGo.transform.localToWorldMatrix, globalData.localToWorldMatrices[0]);
                    Assert.Equal(new Vector3(4f, 5f, 6f), localData.positions[0]);
                    Assert.Equal(Quaternion.identity, localData.rotations[0]);
                    Assert.Equal(Vector3.one, localData.scales[0]);
                }
                finally
                {
                    globalData.Dispose();
                    localData.Dispose();
                }

                // Reparent to root to exercise Hierarchy tracking as well.
                childGo.transform.SetParent(null, false);
                var hierarchyData = dispatcher.GetTransformChangesAndClear(typeof(MeshRenderer), ObjectDispatcher.TransformTrackingType.Hierarchy, Allocator.Temp);
                try
                {
                    Assert.Equal(1, hierarchyData.transformedID.Length);
                    Assert.Equal(0, hierarchyData.parentID[0]);
                }
                finally
                {
                    hierarchyData.Dispose();
                }
            }
            finally
            {
                dispatcher.Dispose();
                UnityEngine.Object.DestroyImmediate(childGo);
                UnityEngine.Object.DestroyImmediate(parentGo);
            }
        }

        static void AssertBitEqual(Vector3 expected, Vector3 actual)
        {
            AssertFloatBitEqual(expected.x, actual.x);
            AssertFloatBitEqual(expected.y, actual.y);
            AssertFloatBitEqual(expected.z, actual.z);
        }

        static void AssertFloatBitEqual(float expected, float actual)
        {
            if (float.IsNaN(expected) && float.IsNaN(actual)) return;
            Assert.Equal(BitConverter.SingleToInt32Bits(expected), BitConverter.SingleToInt32Bits(actual));
        }
    }
}
