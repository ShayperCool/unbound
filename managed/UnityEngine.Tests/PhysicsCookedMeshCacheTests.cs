using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for <see cref="CookedMeshCache"/>: verifies PhysX triangle-mesh
    /// cooking reuse across repeated <see cref="MeshCollider"/> creation and scene reloads,
    /// invalidation on <see cref="Mesh"/> geometry mutations, distinct keys for non-uniform /
    /// negative scales and cooking options, bounded LRU eviction, and exact single-release native
    /// handle ownership on mesh destruction and unload.</summary>
    public sealed class PhysicsCookedMeshCacheTests : IDisposable
    {
        const float Dt = 0.02f;
        static readonly Vector3 Origin = new Vector3(0f, 0f, -2700f);

        readonly List<Object> m_Made = new List<Object>();
        readonly bool m_AutoSync;
        readonly bool m_Backfaces;
        readonly SimulationMode m_Mode;
        readonly int m_PreviousMaxEntries;

        public PhysicsCookedMeshCacheTests()
        {
            m_AutoSync = Physics.autoSyncTransforms;
            m_Backfaces = Physics.queriesHitBackfaces;
            m_Mode = Physics.simulationMode;
            m_PreviousMaxEntries = CookedMeshCache.s_MaxEntries;

            Physics.autoSyncTransforms = true;
            Physics.queriesHitBackfaces = false;
            Physics.simulationMode = SimulationMode.Script;
            CookedMeshCache.Clear();
            CookedMeshCache.s_MaxEntries = CookedMeshCache.DefaultMaxEntries;
        }

        public void Dispose()
        {
            for (int i = 0; i < m_Made.Count; i++)
                if (m_Made[i] != null && !m_Made[i].m_Destroyed)
                    Object.DestroyImmediate(m_Made[i]);
            CookedMeshCache.s_MaxEntries = m_PreviousMaxEntries;
            CookedMeshCache.Clear();
            Physics.Simulate(Dt);
            Physics.autoSyncTransforms = m_AutoSync;
            Physics.queriesHitBackfaces = m_Backfaces;
            Physics.simulationMode = m_Mode;
        }

        GameObject MakeGo(string name, Vector3 position, Quaternion? rotation = null, Vector3? scale = null)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            if (rotation.HasValue) go.transform.rotation = rotation.Value;
            if (scale.HasValue) go.transform.localScale = scale.Value;
            m_Made.Add(go);
            return go;
        }

        Mesh MakeCube(float halfExtent, string name = "TestCube")
        {
            var mesh = new Mesh { name = name };
            SetCubeGeometry(mesh, halfExtent);
            m_Made.Add(mesh);
            return mesh;
        }

        static void SetCubeGeometry(Mesh mesh, float h)
        {
            var v = new Vector3[8];
            for (int i = 0; i < 8; i++)
                v[i] = new Vector3((i & 1) != 0 ? h : -h, (i & 2) != 0 ? h : -h, (i & 4) != 0 ? h : -h);
            int[] tris =
            {
                0, 6, 2, 0, 4, 6, // -x
                1, 7, 5, 1, 3, 7, // +x
                0, 5, 4, 0, 1, 5, // -y
                2, 7, 3, 2, 6, 7, // +y
                0, 3, 1, 0, 2, 3, // -z
                4, 7, 6, 4, 5, 7, // +z
            };
            mesh.vertices = v;
            mesh.triangles = tris;
            mesh.RecalculateBounds();
        }

        static MeshCollider AttachMeshCollider(GameObject go, Mesh mesh, MeshColliderCookingOptions? options = null, bool convex = false)
        {
            var mc = go.AddComponent<MeshCollider>();
            mc.convex = convex;
            if (options.HasValue) mc.cookingOptions = options.Value;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();
            return mc;
        }

        [Fact]
        public void RepeatedMeshColliderCreationAndSceneReloadReuseCookedTriangleMesh()
        {
            var mesh = MakeCube(1f, "ReloadedCube");

            int cooks0 = CookedMeshCache.s_CookCount;
            int hits0 = CookedMeshCache.s_HitCount;

            var pos1 = Origin + new Vector3(123.4f, 56.7f, -89.1f);
            var go1 = MakeGo("Instance1", pos1, Quaternion.Euler(25f, 40f, 15f), Vector3.one);
            AttachMeshCollider(go1, mesh);

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(0, CookedMeshCache.s_HitCount - hits0);
            Assert.Equal(1, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pos1 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Second collider at a completely different position & rotation shares the same cooked mesh.
            var pos2 = Origin + new Vector3(-210.5f, 12.25f, 44.0f);
            var go2 = MakeGo("Instance2", pos2, Quaternion.Euler(0f, 90f, 0f), Vector3.one);
            AttachMeshCollider(go2, mesh);

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_HitCount - hits0);
            Assert.Equal(1, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pos2 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Simulate scene reload: destroy existing colliders, keep persistent Mesh, create new collider.
            Object.DestroyImmediate(go1);
            Object.DestroyImmediate(go2);
            Physics.SyncTransforms();
            Assert.Equal(1, CookedMeshCache.Count);

            var pos3 = Origin + new Vector3(10f, 0f, 0f);
            var go3 = MakeGo("ReloadedInstance", pos3, Quaternion.identity, Vector3.one);
            AttachMeshCollider(go3, mesh);

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(pos3 + new Vector3(0f, 0f, 5f), Vector3.back, out var hit, 10f));
            Assert.InRange(hit.distance, 3.9f, 4.1f);
        }

        [Fact]
        public void MeshMutationInvalidatesCacheAndRecooksUpdatedGeometry()
        {
            var mesh = MakeCube(1f, "MutableCube");
            var pos = Origin + new Vector3(40f, 0f, 0f);
            var go = MakeGo("MutableGo", pos);
            var mc = AttachMeshCollider(go, mesh);

            // Initially half-extent 1: ray at x = +3 misses, ray at x = +0.5 hits.
            Assert.True(Physics.Raycast(pos + new Vector3(0.5f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pos + new Vector3(3.0f, 0f, 5f), Vector3.back, out _, 10f));

            int cooksBefore = CookedMeshCache.s_CookCount;
            int destroysBefore = CookedMeshCache.s_DestroyCount;

            // Mutate vertices to half-extent 4 and trigger collider rebuild.
            SetCubeGeometry(mesh, 4f);
            mc.sharedMesh = null;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooksBefore);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroysBefore);
            Assert.Equal(1, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pos + new Vector3(3.0f, 0f, 10f), Vector3.back, out _, 20f));

            // Mutate triangles to remove all +z faces (keep only -x face).
            cooksBefore = CookedMeshCache.s_CookCount;
            destroysBefore = CookedMeshCache.s_DestroyCount;
            mesh.SetTriangles(new[] { 0, 2, 6, 0, 6, 4 }, 0);
            mc.sharedMesh = null;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooksBefore);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroysBefore);
            Assert.False(Physics.Raycast(pos + new Vector3(0f, 0f, 10f), Vector3.back, out _, 20f));

            // Clear() empties mesh: must not hit stale cached entry.
            mesh.Clear();
            mc.sharedMesh = null;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();
            Assert.False(Physics.Raycast(pos + new Vector3(-10f, 0f, 0f), Vector3.right, out _, 20f));
        }

        [Fact]
        public void ScaleSignNonUniformAndCookingOptionsProduceDistinctCacheEntries()
        {
            // Asymmetric triangle in +X half-space (x in [1, 3], facing +Z) so mirroring X flips both
            // its position (to [-3, -1]) and its winding.
            var mesh = new Mesh
            {
                name = "AsymmetricTri",
                vertices = new[]
                {
                    new Vector3(1f, -1f, 0f),
                    new Vector3(3f, -1f, 0f),
                    new Vector3(2f, 2f, 0f),
                },
                triangles = new[] { 0, 2, 1 },
            };
            mesh.RecalculateBounds();
            m_Made.Add(mesh);

            int cooks0 = CookedMeshCache.s_CookCount;
            int hits0 = CookedMeshCache.s_HitCount;

            var pPos = Origin + new Vector3(80f, 0f, 0f);
            var goPos = MakeGo("PositiveScale", pPos, Quaternion.identity, Vector3.one);
            AttachMeshCollider(goPos, mesh);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);

            // Non-uniform scale (2, 1, 1): shares the unit-scale PxTriangleMesh via PxMeshScale.
            var pNonUni = Origin + new Vector3(120f, 0f, 0f);
            var goNonUni = MakeGo("NonUniformScale", pNonUni, Quaternion.identity, new Vector3(2f, 1f, 1f));
            AttachMeshCollider(goNonUni, mesh);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_HitCount - hits0);

            // Negative scale (-1, 1, 1): also shares the unit-scale PxTriangleMesh via PxMeshScale.
            var pNeg = Origin + new Vector3(160f, 0f, 0f);
            var goNeg = MakeGo("NegativeScale", pNeg, Quaternion.identity, new Vector3(-1f, 1f, 1f));
            AttachMeshCollider(goNeg, mesh);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.s_HitCount - hits0);

            // Repeating (-1, 1, 1) hits the same cached unit-scale entry.
            var pNeg2 = Origin + new Vector3(200f, 0f, 0f);
            var goNeg2 = MakeGo("NegativeScale2", pNeg2, Quaternion.identity, new Vector3(-1f, 1f, 1f));
            AttachMeshCollider(goNeg2, mesh);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(3, CookedMeshCache.s_HitCount - hits0);

            // Verify geometry actually reflects both non-uniform (x in [2, 6]) and mirrored X (x in [-3, -1]),
            // including Unity's default queriesHitBackfaces = false front-face/outward-normal & backface-miss contract.
            Physics.queriesHitBackfaces = false;
            Assert.True(Physics.Raycast(pPos + new Vector3(2f, 0f, -5f), Vector3.forward, out var hitPos, 10f));
            Assert.True(Vector3.Dot(hitPos.normal, Vector3.back) > 0.99f);
            Assert.False(Physics.Raycast(pPos + new Vector3(2f, 0f, 5f), Vector3.back, out _, 10f));

            Assert.True(Physics.Raycast(pNonUni + new Vector3(4f, 0f, -5f), Vector3.forward, out var hitNonUni, 10f));
            Assert.True(Vector3.Dot(hitNonUni.normal, Vector3.back) > 0.99f);
            Assert.False(Physics.Raycast(pNonUni + new Vector3(4f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pNonUni + new Vector3(1.5f, 0f, -5f), Vector3.forward, out _, 10f));

            // PhysX PxMeshScale(-1, 1, 1) flips winding for negative determinant so the mirrored triangle
            // keeps the same outward front-face normal (-Z) and still culls backfaces from +Z.
            Assert.True(Physics.Raycast(pNeg + new Vector3(-2f, 0f, -5f), Vector3.forward, out var hitNeg, 10f));
            Assert.True(Vector3.Dot(hitNeg.normal, Vector3.back) > 0.99f);
            Assert.False(Physics.Raycast(pNeg + new Vector3(-2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pNeg + new Vector3(2f, 0f, -5f), Vector3.forward, out _, 10f));

            Physics.queriesHitBackfaces = true;
            Assert.True(Physics.Raycast(pPos + new Vector3(2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pPos + new Vector3(-2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(pNonUni + new Vector3(4f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pNonUni + new Vector3(1.5f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(pNeg + new Vector3(-2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pNeg + new Vector3(2f, 0f, 5f), Vector3.back, out _, 10f));

            // Different cookingOptions on same mesh + scale: distinct cache entry.
            var pOpt = Origin + new Vector3(240f, 0f, 0f);
            var goOpt = MakeGo("CookingOptionsNone", pOpt, Quaternion.identity, Vector3.one);
            AttachMeshCollider(goOpt, mesh, MeshColliderCookingOptions.None);
            Assert.Equal(2, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.Count);
        }

        [Fact]
        public void RigidOffsetRotatedChildConcaveColliderReusesCachedTriangleMesh()
        {
            var mesh = MakeCube(1f, "OffsetChildCube");
            int cooks0 = CookedMeshCache.s_CookCount;
            int hits0 = CookedMeshCache.s_HitCount;

            // Seed cache with a static unrotated collider at scale (1, 1, 1).
            var staticPos = Origin + new Vector3(-40f, 0f, 0f);
            var staticGo = MakeGo("StaticSeed", staticPos);
            AttachMeshCollider(staticGo, mesh);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);

            var parentPos = Origin + new Vector3(-60f, 0f, 0f);
            var parent = MakeGo("KinematicParent", parentPos);
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = true;

            var child1 = MakeGo("OffsetChild1", Vector3.zero);
            child1.transform.SetParent(parent.transform, worldPositionStays: false);
            child1.transform.localPosition = new Vector3(5f, 0f, 0f);
            child1.transform.localRotation = Quaternion.Euler(0f, 35f, 0f);
            AttachMeshCollider(child1, mesh);

            // Rigid offset/rotated child hits the exact same cached triangle mesh as the unrotated static collider.
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(parentPos + new Vector3(5f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(parentPos + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Second offset/rotated child at a different pose also hits the same cached entry.
            var child2 = MakeGo("OffsetChild2", Vector3.zero);
            child2.transform.SetParent(parent.transform, worldPositionStays: false);
            child2.transform.localPosition = new Vector3(-6f, 2f, 0f);
            child2.transform.localRotation = Quaternion.Euler(15f, -50f, 20f);
            AttachMeshCollider(child2, mesh);

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(parentPos + new Vector3(-6f, 2f, 5f), Vector3.back, out _, 10f));

            // Mirrored (negative-determinant) rotated child reuses the unit-scale cached mesh via PxMeshScale and collides accurately.
            var childMirrored = MakeGo("MirroredChild", Vector3.zero);
            childMirrored.transform.SetParent(parent.transform, worldPositionStays: false);
            childMirrored.transform.localPosition = new Vector3(0f, 6f, 0f);
            childMirrored.transform.localRotation = Quaternion.Euler(0f, 45f, 0f);
            childMirrored.transform.localScale = new Vector3(-1f, 1f, 1f);
            AttachMeshCollider(childMirrored, mesh);

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(3, CookedMeshCache.s_HitCount - hits0);
            Physics.queriesHitBackfaces = true;
            Assert.True(Physics.Raycast(parentPos + new Vector3(0f, 6f, 5f), Vector3.back, out _, 10f));

            Object.DestroyImmediate(parent);
            Physics.SyncTransforms();
        }

        [Fact]
        public void DehydratedMeshHitsCookedMeshCacheWithoutRehydrating()
        {
            var mesh = MakeCube(1f, "DehydratedCachedCube");
            var p1 = Origin + new Vector3(320f, 0f, 0f);
            var go1 = MakeGo("DehydratedFirst", p1);
            AttachMeshCollider(go1, mesh);

            int cooksBefore = CookedMeshCache.s_CookCount;
            int hitsBefore = CookedMeshCache.s_HitCount;
            int hydratorCalls = 0;

            // Simulate post-upload dehydration (preserves m_ContentVersion and submesh metadata).
            var prevHydrator = Mesh.DeferredMeshHydrator;
            try
            {
                Mesh.DeferredMeshHydrator = m =>
                {
                    if (ReferenceEquals(m, mesh)) hydratorCalls++;
                    return false;
                };
                mesh.m_DeferredVertexCount = mesh.m_Vertices.Length;
                mesh.m_Vertices = Array.Empty<Vector3>();
                mesh.m_DeferredModel = true;

                // Attaching another collider at a different scale must hit CookedMeshCache directly
                // WITHOUT calling EnsureModelLoaded / DeferredMeshHydrator!
                var p2 = Origin + new Vector3(360f, 0f, 0f);
                var go2 = MakeGo("DehydratedSecond", p2, Quaternion.identity, new Vector3(2f, 2f, 2f));
                AttachMeshCollider(go2, mesh);

                Assert.Equal(0, hydratorCalls);
                Assert.True(mesh.m_DeferredModel, "cache hit must leave dehydrated mesh dehydrated");
                Assert.Equal(0, CookedMeshCache.s_CookCount - cooksBefore);
                Assert.Equal(1, CookedMeshCache.s_HitCount - hitsBefore);
                Assert.True(Physics.Raycast(p2 + new Vector3(0.9f, 0f, 5f), Vector3.back, out _, 10f));
            }
            finally
            {
                Mesh.DeferredMeshHydrator = prevHydrator;
                mesh.m_DeferredModel = false;
            }
        }

        [Fact]
        public void ShearedChildConcaveColliderBypassesCacheCleanly()
        {
            var mesh = MakeCube(1f, "ShearedChildCube");
            var parentPos = Origin + new Vector3(-90f, 0f, 0f);
            var parent = MakeGo("NonUniformParent", parentPos, Quaternion.identity, new Vector3(2f, 1f, 1f));
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = true;

            var child = MakeGo("ShearedChild", Vector3.zero);
            child.transform.SetParent(parent.transform, worldPositionStays: false);
            child.transform.localPosition = new Vector3(3f, 0f, 0f);
            child.transform.localRotation = Quaternion.Euler(0f, 0f, 45f);

            int cacheBefore = CookedMeshCache.Count;
            AttachMeshCollider(child, mesh);

            // Non-uniform parent + rotated child produces shear (non-orthogonal basis) -> bypasses cache cleanly.
            Assert.Equal(cacheBefore, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(parentPos + new Vector3(6f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(parentPos + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            Object.DestroyImmediate(parent);
            Physics.SyncTransforms();
        }

        [Fact]
        public void ConvexMeshColliderReusesCookedHullAcrossInstancesAndChildOffsets()
        {
            var mesh = MakeCube(1f, "ConvexCube");
            int cooks0 = CookedMeshCache.s_CookCount;
            int hits0 = CookedMeshCache.s_HitCount;

            var p1 = Origin + new Vector3(300f, 0f, 0f);
            var go1 = MakeGo("Convex1", p1, Quaternion.Euler(10f, 20f, 30f), Vector3.one);
            AttachMeshCollider(go1, mesh, convex: true);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(0, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(p1 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Second convex instance at a different pose hits the cache.
            var p2 = Origin + new Vector3(320f, 0f, 0f);
            var go2 = MakeGo("Convex2", p2, Quaternion.Euler(0f, 60f, 0f), Vector3.one);
            var rb2 = go2.AddComponent<Rigidbody>();
            rb2.isKinematic = true;
            AttachMeshCollider(go2, mesh, convex: true);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(p2 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Offset/rotated child convex collider on a Rigidbody also reuses the same cooked hull.
            var child = MakeGo("ConvexChild", Vector3.zero);
            child.transform.SetParent(go2.transform, worldPositionStays: false);
            child.transform.localPosition = new Vector3(0f, 5f, 0f);
            child.transform.localRotation = Quaternion.Euler(25f, 15f, 0f);
            AttachMeshCollider(child, mesh, convex: true);
            Assert.Equal(1, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.s_HitCount - hits0);
            Assert.True(Physics.Raycast(p2 + new Vector3(0f, 5f, 5f), Vector3.back, out _, 10f));

            // Concave MeshCollider on the same mesh + scale must NOT collide with the convex cache entry.
            var pConcave = Origin + new Vector3(340f, 0f, 0f);
            var goConcave = MakeGo("ConcaveSameMesh", pConcave);
            AttachMeshCollider(goConcave, mesh, convex: false);
            Assert.Equal(2, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pConcave + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Unmeasured release (localFrame == false) uses a distinct convex key.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var pUnmeasured = Origin + new Vector3(360f, 0f, 0f);
                var goUnmeasured = MakeGo("ConvexUnmeasured", pUnmeasured);
                AttachMeshCollider(goUnmeasured, mesh, convex: true);
                Assert.Equal(3, CookedMeshCache.s_CookCount - cooks0);
                Assert.Equal(3, CookedMeshCache.Count);
                Assert.True(Physics.Raycast(pUnmeasured + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
            }
        }

        [Fact]
        public void ConvexMeshMutationInvalidatesCacheAndRecooksUpdatedHull()
        {
            var mesh = MakeCube(1f, "MutableConvexCube");
            var pos = Origin + new Vector3(400f, 0f, 0f);
            var go = MakeGo("MutableConvexGo", pos);
            var mc = AttachMeshCollider(go, mesh, convex: true);

            Assert.True(Physics.Raycast(pos + new Vector3(0.5f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pos + new Vector3(3.0f, 0f, 5f), Vector3.back, out _, 10f));

            int cooksBefore = CookedMeshCache.s_CookCount;
            int destroysBefore = CookedMeshCache.s_DestroyCount;

            SetCubeGeometry(mesh, 4f);
            mc.sharedMesh = null;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();

            Assert.Equal(1, CookedMeshCache.s_CookCount - cooksBefore);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroysBefore);
            Assert.Equal(1, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pos + new Vector3(3.0f, 0f, 10f), Vector3.back, out _, 20f));

            mesh.Clear();
            mc.sharedMesh = null;
            mc.sharedMesh = mesh;
            Physics.SyncTransforms();
            Assert.False(Physics.Raycast(pos + new Vector3(0f, 0f, 10f), Vector3.back, out _, 20f));
        }

        [Fact]
        public void ConvexHullLruEvictionDestroyAndDisabledCacheReleaseHandlesCleanly()
        {
            CookedMeshCache.s_MaxEntries = 2;
            int cooks0 = CookedMeshCache.s_CookCount;
            int destroys0 = CookedMeshCache.s_DestroyCount;

            var m1 = MakeCube(1f, "ConvexLru1");
            var m2 = MakeCube(1.5f, "ConvexLru2");
            var m3 = MakeCube(2f, "ConvexLru3");

            var p1 = Origin + new Vector3(440f, 0f, 0f);
            var p2 = Origin + new Vector3(460f, 0f, 0f);
            var p3 = Origin + new Vector3(480f, 0f, 0f);

            var go1 = MakeGo("ConvexLruGo1", p1);
            AttachMeshCollider(go1, m1, convex: true);
            var go2 = MakeGo("ConvexLruGo2", p2);
            AttachMeshCollider(go2, m2, convex: true);
            Assert.Equal(2, CookedMeshCache.Count);

            // Evict m1 via LRU.
            var go3 = MakeGo("ConvexLruGo3", p3);
            AttachMeshCollider(go3, m3, convex: true);
            Assert.Equal(3, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroys0);
            Assert.True(Physics.Raycast(p1 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(p2 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(p3 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            Object.DestroyImmediate(m2);
            Assert.Equal(2, CookedMeshCache.s_DestroyCount - destroys0);

            Object.DestroyImmediate(go1);
            Object.DestroyImmediate(go2);
            Object.DestroyImmediate(go3);
            Physics.SyncTransforms();

            Object.DestroyImmediate(m3);
            Assert.Equal(0, CookedMeshCache.Count);
            Assert.Equal(3, CookedMeshCache.s_DestroyCount - destroys0);

            // Disabled cache (s_MaxEntries = 0) still attaches convex shape and releases its temporary hull ref.
            CookedMeshCache.s_MaxEntries = 0;
            var pDisabled = Origin + new Vector3(500f, 0f, 0f);
            var goDisabled = MakeGo("ConvexDisabledCache", pDisabled);
            AttachMeshCollider(goDisabled, m1, convex: true);
            Assert.Equal(0, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(pDisabled + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
        }

        [Fact]
        public void LruEvictionAndMeshDestroyReleaseNativeHandlesExactlyOnceWithoutDoubleFree()
        {
            CookedMeshCache.s_MaxEntries = 2;
            int cooks0 = CookedMeshCache.s_CookCount;
            int destroys0 = CookedMeshCache.s_DestroyCount;

            var m1 = MakeCube(1f, "LruMesh1");
            var m2 = MakeCube(1.5f, "LruMesh2");
            var m3 = MakeCube(2f, "LruMesh3");

            var p1 = Origin + new Vector3(-120f, 0f, 0f);
            var p2 = Origin + new Vector3(-140f, 0f, 0f);
            var p3 = Origin + new Vector3(-160f, 0f, 0f);

            var go1 = MakeGo("LruGo1", p1);
            AttachMeshCollider(go1, m1);
            var go2 = MakeGo("LruGo2", p2);
            AttachMeshCollider(go2, m2);
            Assert.Equal(2, CookedMeshCache.Count);
            Assert.Equal(0, CookedMeshCache.s_DestroyCount - destroys0);

            // Third distinct mesh evicts LRU tail (m1) and calls ua3_mesh_destroy once.
            var go3 = MakeGo("LruGo3", p3);
            AttachMeshCollider(go3, m3);
            Assert.Equal(3, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(2, CookedMeshCache.Count);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroys0);

            // Active shape on evicted m1 remains valid because PhysX PxTriangleMeshGeometry holds a ref.
            Assert.True(Physics.Raycast(p1 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(p2 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(p3 + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            // Destroying m2 while go2 is still alive immediately evicts and releases m2's cache ref.
            Object.DestroyImmediate(m2);
            Assert.Equal(1, CookedMeshCache.Count);
            Assert.Equal(2, CookedMeshCache.s_DestroyCount - destroys0);

            // Destroying go1, go2, go3 afterwards must not double-free any cached handle.
            Object.DestroyImmediate(go1);
            Object.DestroyImmediate(go2);
            Object.DestroyImmediate(go3);
            Physics.SyncTransforms();

            // Destroying remaining m3 releases the last cached ref (exact 1:1 with cooks).
            Object.DestroyImmediate(m3);
            Assert.Equal(0, CookedMeshCache.Count);
            Assert.Equal(3, CookedMeshCache.s_DestroyCount - destroys0);
        }

        [Fact]
        public void UnloadUnusedAssetsKeepsLiveMeshCachedAndPurgesCollectedMesh()
        {
            var liveMesh = MakeCube(1f, "LiveCachedMesh");
            var livePos = Origin + new Vector3(-220f, 0f, 0f);
            var liveGo = MakeGo("LiveGo", livePos);
            AttachMeshCollider(liveGo, liveMesh);

            int destroysBefore = CookedMeshCache.s_DestroyCount;
            CookAndDropTemporaryMesh(Origin + new Vector3(-240f, 0f, 0f));
            Assert.Equal(2, CookedMeshCache.Count);

            using (TestRelease.Pin(TestRelease.Unmeasured))
                Resources.UnloadUnusedAssets();
            // Force one GC + purge to guarantee the dropped temporary Mesh weak ref is dead.
            GC.Collect(2, GCCollectionMode.Forced, blocking: true);
            CookedMeshCache.PurgeDeadEntries();

            Assert.Equal(1, CookedMeshCache.Count);
            Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroysBefore);

            // Live mesh stayed cached across UnloadUnusedAssets: a new collider hits with zero cooks.
            int cooksBefore = CookedMeshCache.s_CookCount;
            var liveGo2 = MakeGo("LiveGo2", livePos + new Vector3(10f, 0f, 0f));
            AttachMeshCollider(liveGo2, liveMesh);
            Assert.Equal(0, CookedMeshCache.s_CookCount - cooksBefore);

            // LowMemory clears the entire cooked cache cleanly.
            Application.Internal_LowMemory();
            Assert.Equal(0, CookedMeshCache.Count);
            Assert.Equal(2, CookedMeshCache.s_DestroyCount - destroysBefore);
        }

        [Fact]
        public void AssetBundleUnloadTruePurgesDeadCookedMeshesAndKeepsLiveMeshes()
        {
            var liveMesh = MakeCube(1f, "LiveBundleCachedMesh");
            var livePos = Origin + new Vector3(-260f, 0f, 0f);
            var liveGo = MakeGo("LiveBundleGo", livePos);
            AttachMeshCollider(liveGo, liveMesh);

            int destroysBefore = CookedMeshCache.s_DestroyCount;
            CookAndDropTemporaryMesh(Origin + new Vector3(-280f, 0f, 0f));
            Assert.Equal(2, CookedMeshCache.Count);

            // Collect the temporary Mesh so its WeakReference in CookedMeshCache is dead,
            // without calling CookedMeshCache.PurgeDeadEntries() directly.
            for (int i = 0; i < 3; i++)
            {
                GC.Collect(2, GCCollectionMode.Forced, blocking: true);
                GC.WaitForPendingFinalizers();
            }
            Assert.Equal(2, CookedMeshCache.Count);

            var prevCall = Native.CallOverride;
            Native.CallOverride = (_, _) => "{}";
            try
            {
                // Control: Unload(false) must NOT purge dead cooked meshes.
                var keepBundle = new AssetBundle { m_NativeId = 999001, m_AssetFile = "CAB-cook-keep" };
                keepBundle.Unload(false);
                Assert.Equal(2, CookedMeshCache.Count);

                // Unload(true) must purge dead cooked meshes while keeping live meshes cached.
                var unloadBundle = new AssetBundle { m_NativeId = 999002, m_AssetFile = "CAB-cook-purge" };
                unloadBundle.Unload(true);
                Assert.Equal(1, CookedMeshCache.Count);
                Assert.Equal(1, CookedMeshCache.s_DestroyCount - destroysBefore);

                int cooksBefore = CookedMeshCache.s_CookCount;
                var liveGo2 = MakeGo("LiveBundleGo2", livePos + new Vector3(10f, 0f, 0f));
                AttachMeshCollider(liveGo2, liveMesh);
                Assert.Equal(0, CookedMeshCache.s_CookCount - cooksBefore);
            }
            finally
            {
                Native.CallOverride = prevCall;
            }
        }

        [Fact]
        public void NativeSkinReadbackPendingMeshColliderRehydratesAndHitsRaycast()
        {
            Assert.True(SkinningNative.HasRetained, "Native retained skinning must be available");
            var root = MakeGo("SkinColliderRig", Origin + new Vector3(-320f, 0f, 0f));
            var boneGo = MakeGo("SkinColliderBone", Origin + new Vector3(-320f, 0f, 0f));
            boneGo.transform.SetParent(root.transform, worldPositionStays: true);

            var srcMesh = MakeCube(1f, "SkinColliderSource");
            int vc = srcMesh.m_Vertices.Length;
            var weights = new BoneWeight[vc];
            for (int i = 0; i < vc; i++)
                weights[i] = new BoneWeight { boneIndex0 = 0, weight0 = 1f };
            srcMesh.boneWeights = weights;
            srcMesh.bindposes = new[] { Matrix4x4.identity };
            srcMesh.SetReadableQuietly(false);

            var smr = root.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = srcMesh;
            smr.bones = new[] { boneGo.transform };
            smr.rootBone = boneGo.transform;

            SkinnedMeshTests.NextSkinningFrame();
            var deformed = smr.DrawGeometry(out _);
            Assert.NotNull(deformed);
            Assert.NotEqual(0UL, deformed.m_NativeSkinOutputId);
            Assert.True(deformed.m_NativeSkinReadbackPending);
            // Simulate post-upload ReleaseNativeSkinDeformedCpuArrays() clearing managed m_Vertices
            // while m_NativeSkinReadbackPending and vertexCount remain active.
            deformed.m_Vertices = Array.Empty<Vector3>();
            Assert.Empty(deformed.m_Vertices);
            Assert.Equal(vc, deformed.vertexCount);

            var colPos = Origin + new Vector3(-340f, 0f, 0f);
            var colGo = MakeGo("SkinColliderTarget", colPos);
            AttachMeshCollider(colGo, deformed);

            Assert.False(deformed.m_NativeSkinReadbackPending);
            Assert.Equal(vc, deformed.m_Vertices.Length);
            Assert.True(Physics.Raycast(colPos + new Vector3(0f, 0f, -5f), Vector3.forward, out _, 10f));
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void CookAndDropTemporaryMesh(Vector3 pos)
        {
            var tempMesh = new Mesh { name = "TempUnreferencedMesh" };
            SetCubeGeometry(tempMesh, 1f);
            var tempGo = new GameObject("TempMeshGo");
            tempGo.transform.position = pos;
            AttachMeshCollider(tempGo, tempMesh);
            Object.DestroyImmediate(tempGo);
            Physics.SyncTransforms();
        }
    }
}
