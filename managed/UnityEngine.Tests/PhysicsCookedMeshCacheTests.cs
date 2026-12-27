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

        static MeshCollider AttachMeshCollider(GameObject go, Mesh mesh, MeshColliderCookingOptions? options = null)
        {
            var mc = go.AddComponent<MeshCollider>();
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

            // Non-uniform scale (2, 1, 1): distinct cache entry.
            var pNonUni = Origin + new Vector3(120f, 0f, 0f);
            var goNonUni = MakeGo("NonUniformScale", pNonUni, Quaternion.identity, new Vector3(2f, 1f, 1f));
            AttachMeshCollider(goNonUni, mesh);
            Assert.Equal(2, CookedMeshCache.s_CookCount - cooks0);

            // Negative scale (-1, 1, 1): distinct cache entry (mirrored + flipped winding).
            var pNeg = Origin + new Vector3(160f, 0f, 0f);
            var goNeg = MakeGo("NegativeScale", pNeg, Quaternion.identity, new Vector3(-1f, 1f, 1f));
            AttachMeshCollider(goNeg, mesh);
            Assert.Equal(3, CookedMeshCache.s_CookCount - cooks0);

            // Repeating (-1, 1, 1) must HIT the cached mirrored entry.
            var pNeg2 = Origin + new Vector3(200f, 0f, 0f);
            var goNeg2 = MakeGo("NegativeScale2", pNeg2, Quaternion.identity, new Vector3(-1f, 1f, 1f));
            AttachMeshCollider(goNeg2, mesh);
            Assert.Equal(3, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(1, CookedMeshCache.s_HitCount - hits0);

            // Verify geometry actually reflects mirrored X (with backfaces enabled so mirrored winding hits).
            Physics.queriesHitBackfaces = true;
            Assert.True(Physics.Raycast(pPos + new Vector3(2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pPos + new Vector3(-2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.True(Physics.Raycast(pNeg + new Vector3(-2f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(pNeg + new Vector3(2f, 0f, 5f), Vector3.back, out _, 10f));

            // Different cookingOptions on same mesh + scale: distinct cache entry.
            var pOpt = Origin + new Vector3(240f, 0f, 0f);
            var goOpt = MakeGo("CookingOptionsNone", pOpt, Quaternion.identity, Vector3.one);
            AttachMeshCollider(goOpt, mesh, MeshColliderCookingOptions.None);
            Assert.Equal(4, CookedMeshCache.s_CookCount - cooks0);
            Assert.Equal(4, CookedMeshCache.Count);
        }

        [Fact]
        public void NonPureScaleOffsetChildColliderBypassesCacheCleanly()
        {
            var mesh = MakeCube(1f, "OffsetChildCube");
            var parentPos = Origin + new Vector3(-60f, 0f, 0f);
            var parent = MakeGo("KinematicParent", parentPos);
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = true;

            var child = MakeGo("OffsetChild", parentPos);
            child.transform.SetParent(parent.transform, worldPositionStays: false);
            child.transform.localPosition = new Vector3(5f, 0f, 0f);
            child.transform.localRotation = Quaternion.Euler(0f, 35f, 0f);

            int cacheBefore = CookedMeshCache.Count;
            AttachMeshCollider(child, mesh);

            // Offset/rotated child collider has non-pure-scale toBody -> bypasses cache without polluting it.
            Assert.Equal(cacheBefore, CookedMeshCache.Count);
            Assert.True(Physics.Raycast(parentPos + new Vector3(5f, 0f, 5f), Vector3.back, out _, 10f));
            Assert.False(Physics.Raycast(parentPos + new Vector3(0f, 0f, 5f), Vector3.back, out _, 10f));

            Object.DestroyImmediate(parent);
            Physics.SyncTransforms();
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
