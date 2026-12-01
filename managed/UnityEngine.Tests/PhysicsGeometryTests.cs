using System;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.LowLevelPhysics;
using Xunit;

namespace UnityEngine.Tests
{
    public class PhysicsGeometryTests
    {
        static int StubHits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        [Fact]
        public void GeometryHolderRoundTripsAllSixGeometryTypesAndRejectsMismatch()
        {
            var box = GeometryHolder.Create(new BoxGeometry(new Vector3(1.5f, 2.5f, 3.5f)));
            Assert.Equal(GeometryType.Box, box.Type);
            Assert.Equal(new Vector3(1.5f, 2.5f, 3.5f), box.As<BoxGeometry>().HalfExtents);
            var ex = Assert.Throws<InvalidOperationException>(() => box.As<SphereGeometry>());
            Assert.Equal("Unable to get geometry of type Sphere from a geometry holder that stores 3.", ex.Message);

            var sphere = GeometryHolder.Create(new SphereGeometry(4.25f));
            Assert.Equal(GeometryType.Sphere, sphere.Type);
            Assert.Equal(4.25f, sphere.As<SphereGeometry>().Radius);

            var capsule = GeometryHolder.Create(new CapsuleGeometry(0.75f, 1.25f));
            Assert.Equal(GeometryType.Capsule, capsule.Type);
            var capVal = capsule.As<CapsuleGeometry>();
            Assert.Equal(0.75f, capVal.Radius);
            Assert.Equal(1.25f, capVal.HalfLength);

            var rot = Quaternion.Euler(15f, 30f, 45f);
            var convex = GeometryHolder.Create(new ConvexMeshGeometry { Scale = new Vector3(2f, 3f, 4f), ScaleAxisRotation = rot });
            Assert.Equal(GeometryType.ConvexMesh, convex.Type);
            var convVal = convex.As<ConvexMeshGeometry>();
            Assert.Equal(new Vector3(2f, 3f, 4f), convVal.Scale);
            Assert.Equal(rot, convVal.ScaleAxisRotation);

            var tri = GeometryHolder.Create(new TriangleMeshGeometry { Scale = new Vector3(5f, 6f, 7f), ScaleAxisRotation = rot });
            Assert.Equal(GeometryType.TriangleMesh, tri.Type);
            var triVal = tri.As<TriangleMeshGeometry>();
            Assert.Equal(new Vector3(5f, 6f, 7f), triVal.Scale);
            Assert.Equal(rot, triVal.ScaleAxisRotation);

            var terrain = GeometryHolder.Create(new TerrainGeometry());
            Assert.Equal(GeometryType.Terrain, terrain.Type);
            Assert.Equal(GeometryType.Terrain, terrain.As<TerrainGeometry>().GeometryType);

            var invalid = GeometryHolder.Invalid;
            Assert.Equal(GeometryType.Invalid, invalid.Type);
            Assert.Throws<InvalidOperationException>(() => invalid.As<BoxGeometry>());

            // default(GeometryHolder) has m_Type == 0 (GeometryType.Sphere), matching Unity 6000.0.
            GeometryHolder def = default;
            Assert.Equal(GeometryType.Sphere, def.Type);
            Assert.Equal(0f, def.As<SphereGeometry>().Radius);

            // Oversized custom IGeometry is rejected rather than overflowing the holder storage.
            Assert.Throws<ArgumentException>(() => GeometryHolder.Create(new OversizedGeometry()));
        }

        unsafe struct OversizedGeometry : IGeometry
        {
            fixed ulong m_Extra[8];
            public GeometryType GeometryType => GeometryType.Box;
        }

        [Fact]
        public void BoxAndSphereCollidersScaleAbsSyncTransformsClampZeroAndThrowWhenDestroyed()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            bool prevAutoSync = Physics.autoSyncTransforms;
            Physics.autoSyncTransforms = false;
            var go = new GameObject("BoxSphereTest");
            try
            {
                go.transform.localScale = new Vector3(-2f, 3f, -4f);

                var box = go.AddComponent<BoxCollider>();
                box.size = new Vector3(1f, 2f, 3f);
                Assert.Equal(GeometryType.Box, box.GeometryHolder.Type);
                Assert.Equal(new Vector3(1f, 3f, 6f), box.GetGeometry<BoxGeometry>().HalfExtents);

                // With autoSyncTransforms off, GeometryHolder follows the synced shape until SyncTransforms().
                go.transform.localScale = new Vector3(4f, 5f, 6f);
                Assert.Equal(new Vector3(1f, 3f, 6f), box.GetGeometry<BoxGeometry>().HalfExtents);
                Physics.SyncTransforms();
                Assert.Equal(new Vector3(2f, 5f, 9f), box.GetGeometry<BoxGeometry>().HalfExtents);

                // Zero dimension logs Stubs.Ignored and clamps to 1e-4f (matching CreateShape).
                int boxZeroBefore = StubHits("UnityEngine.BoxCollider.GeometryHolder (zero dimension)");
                box.size = new Vector3(0f, 2f, 3f);
                var clampedBox = box.GetGeometry<BoxGeometry>().HalfExtents;
                Assert.Equal(1e-4f, clampedBox.x, 7);
                Assert.Equal(5f, clampedBox.y, 5);
                Assert.Equal(9f, clampedBox.z, 5);
                Assert.Equal(boxZeroBefore + 1, StubHits("UnityEngine.BoxCollider.GeometryHolder (zero dimension)"));

                box.enabled = false;
                Assert.Equal(GeometryType.Invalid, box.GeometryHolder.Type);
                Assert.Throws<InvalidOperationException>(() => box.GetGeometry<BoxGeometry>());
                box.enabled = true;

                go.transform.localScale = new Vector3(-2f, 3f, -4f);
                var sphere = go.AddComponent<SphereCollider>();
                sphere.radius = 0.7f;
                Assert.Equal(GeometryType.Sphere, sphere.GeometryHolder.Type);
                Assert.Equal(2.8f, sphere.GetGeometry<SphereGeometry>().Radius, 5);

                int sphereZeroBefore = StubHits("UnityEngine.SphereCollider.GeometryHolder (zero radius)");
                sphere.radius = 0f;
                Assert.Equal(1e-4f, sphere.GetGeometry<SphereGeometry>().Radius, 7);
                Assert.Equal(sphereZeroBefore + 1, StubHits("UnityEngine.SphereCollider.GeometryHolder (zero radius)"));

                go.SetActive(false);
                Assert.Equal(GeometryType.Invalid, box.GeometryHolder.Type);
                Assert.Equal(GeometryType.Invalid, sphere.GeometryHolder.Type);

                // Destroyed collider throws MissingReferenceException, matching Unity's extern binding.
                Object.DestroyImmediate(box);
                Assert.Throws<MissingReferenceException>(() => box.GeometryHolder);
            }
            finally
            {
                Physics.autoSyncTransforms = prevAutoSync;
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CapsuleColliderAndCharacterControllerMatchMeasuredWorldScaling()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            bool prevAutoSync = Physics.autoSyncTransforms;
            Physics.autoSyncTransforms = false;
            var go = new GameObject("CapsuleTest");
            try
            {
                go.transform.localScale = new Vector3(3f, 1f, 2f);
                var cap = go.AddComponent<CapsuleCollider>();
                cap.radius = 0.5f;
                cap.height = 6f;

                foreach (int dir in new[] { 0, 1, 2 })
                {
                    cap.direction = dir;
                    var cg = cap.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(1.5f, cg.Radius, 5);
                    Assert.Equal(1.5f, cg.HalfLength, 5);
                }

                // Short capsule clamps halfLength to 5e-6f.
                go.transform.localScale = Vector3.one;
                Physics.SyncTransforms();
                cap.radius = 1f;
                cap.height = 0.5f;
                Assert.Equal(5e-6f, cap.GetGeometry<CapsuleGeometry>().HalfLength, 8);

                // Zero radius logs Stubs.Ignored and clamps to 1e-4f.
                int capZeroBefore = StubHits("UnityEngine.CapsuleCollider.GeometryHolder (zero radius)");
                cap.radius = 0f;
                Assert.Equal(1e-4f, cap.GetGeometry<CapsuleGeometry>().Radius, 7);
                Assert.Equal(capZeroBefore + 1, StubHits("UnityEngine.CapsuleCollider.GeometryHolder (zero radius)"));

                // CharacterController scales capsule by 0.8f (k_ScaleCoeff) and tracks synced scale.
                var ccGo = new GameObject("CharacterControllerTest");
                try
                {
                    ccGo.transform.localScale = new Vector3(2f, 2f, 2f);
                    var cc = ccGo.AddComponent<CharacterController>();
                    cc.radius = 0.5f;
                    cc.height = 2f;
                    var ccGeom = cc.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(0.8f, ccGeom.Radius, 5);
                    Assert.Equal(0.8f, ccGeom.HalfLength, 5);

                    // With autoSyncTransforms off, scale change waits for SyncTransforms().
                    ccGo.transform.localScale = new Vector3(3f, 1f, 2f);
                    var ccUnsynced = cc.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(0.8f, ccUnsynced.Radius, 5);
                    Assert.Equal(0.8f, ccUnsynced.HalfLength, 5);

                    // Non-uniform tall capsule: r = 0.5 * max(3,2) = 1.5 -> *0.8 = 1.2;
                    // cylinder = 6*1 - 2*1.5 = 3 -> half = 1.5*0.8 = 1.2.
                    cc.height = 6f;
                    Physics.SyncTransforms();
                    var ccNonUniform = cc.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(1.2f, ccNonUniform.Radius, 5);
                    Assert.Equal(1.2f, ccNonUniform.HalfLength, 5);

                    // Short CharacterController (height <= 2*radius) reports Stubs.Ignored and uses PhysX proxy clamp 4e-5f.
                    int ccShortBefore = StubHits("UnityEngine.CharacterController.GeometryHolder (height <= 2 * radius)");
                    ccGo.transform.localScale = Vector3.one;
                    cc.radius = 1f;
                    cc.height = 1f;
                    Physics.SyncTransforms();
                    var ccShort = cc.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(0.8f, ccShort.Radius, 5);
                    Assert.Equal(4e-5f, ccShort.HalfLength, 8);
                    Assert.Equal(ccShortBefore + 1, StubHits("UnityEngine.CharacterController.GeometryHolder (height <= 2 * radius)"));
                }
                finally
                {
                    Object.DestroyImmediate(ccGo);
                }
            }
            finally
            {
                Physics.autoSyncTransforms = prevAutoSync;
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void MeshTerrainAndWheelCollidersReportExpectedGeometryAndInvalidStates()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("MeshWheelTest");
            var artGo = new GameObject("ArticulationMeshTest");
            var degenGo = new GameObject("DegenerateMeshTest");
            var mirrorGo = new GameObject("MirroredMeshTest");
            var terrainStaticGo = new GameObject("TerrainStaticTest");
            var terrainBodyGo = new GameObject("TerrainBodyTest");
            Mesh mesh = null;
            Mesh degenerateMesh = null;
            TerrainData td = null;
            try
            {
                go.transform.localScale = new Vector3(2f, 3f, 4f);

                var mc = go.AddComponent<MeshCollider>();
                Assert.Equal(GeometryType.Invalid, mc.GeometryHolder.Type);

                mesh = new Mesh
                {
                    vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.forward },
                    triangles = new[] { 0, 1, 2, 0, 2, 3 },
                };
                mc.sharedMesh = mesh;
                Assert.Equal(GeometryType.TriangleMesh, mc.GeometryHolder.Type);
                var tri = mc.GetGeometry<TriangleMeshGeometry>();
                Assert.Equal(new Vector3(2f, 3f, 4f), tri.Scale);
                Assert.Equal(Quaternion.identity, tri.ScaleAxisRotation);

                mc.convex = true;
                Assert.Equal(GeometryType.ConvexMesh, mc.GeometryHolder.Type);
                Assert.Equal(new Vector3(2f, 3f, 4f), mc.GetGeometry<ConvexMeshGeometry>().Scale);

                // Non-convex MeshCollider on a dynamic Rigidbody has no valid PhysX shape.
                mc.convex = false;
                var rb = go.AddComponent<Rigidbody>();
                Assert.Equal(GeometryType.Invalid, mc.GeometryHolder.Type);
                rb.isKinematic = true;
                Assert.Equal(GeometryType.TriangleMesh, mc.GeometryHolder.Type);

                // Non-convex MeshCollider on an ArticulationBody has m_Shape == 0 -> Invalid; convex succeeds.
                artGo.AddComponent<ArticulationBody>();
                var artMc = artGo.AddComponent<MeshCollider>();
                artMc.sharedMesh = mesh;
                Assert.Equal(GeometryType.Invalid, artMc.GeometryHolder.Type);
                artMc.convex = true;
                Assert.Equal(GeometryType.ConvexMesh, artMc.GeometryHolder.Type);

                // Uncookable degenerate mesh produces m_Shape == 0 -> Invalid.
                degenerateMesh = new Mesh
                {
                    vertices = new[] { Vector3.zero, Vector3.zero, Vector3.zero },
                    triangles = new[] { 0, 1, 2 },
                };
                var degenMc = degenGo.AddComponent<MeshCollider>();
                degenMc.sharedMesh = degenerateMesh;
                Assert.Equal(GeometryType.Invalid, degenMc.GeometryHolder.Type);

                // Mirrored MeshCollider logs Stubs.Ignored because decomposition is unmeasured.
                int mirrorBefore = StubHits("UnityEngine.MeshCollider.GeometryHolder (mirrored or sheared scale)");
                mirrorGo.transform.localScale = new Vector3(-2f, 3f, 4f);
                var mirrorMc = mirrorGo.AddComponent<MeshCollider>();
                mirrorMc.sharedMesh = mesh;
                Assert.Equal(GeometryType.TriangleMesh, mirrorMc.GeometryHolder.Type);
                Assert.Equal(mirrorBefore + 1, StubHits("UnityEngine.MeshCollider.GeometryHolder (mirrored or sheared scale)"));

                // TerrainCollider succeeds on a static GameObject, and returns Invalid on a Rigidbody.
                var tcStatic = terrainStaticGo.AddComponent<TerrainCollider>();
                Assert.Equal(GeometryType.Invalid, tcStatic.GeometryHolder.Type);
                td = new TerrainData();
                tcStatic.terrainData = td;
                Assert.Equal(GeometryType.Terrain, tcStatic.GeometryHolder.Type);

                terrainBodyGo.AddComponent<Rigidbody>();
                var tcBody = terrainBodyGo.AddComponent<TerrainCollider>();
                tcBody.terrainData = td;
                Assert.Equal(GeometryType.Invalid, tcBody.GeometryHolder.Type);

                var wc = go.AddComponent<WheelCollider>();
                Assert.Equal(GeometryType.Invalid, wc.GeometryHolder.Type);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(artGo);
                Object.DestroyImmediate(degenGo);
                Object.DestroyImmediate(mirrorGo);
                Object.DestroyImmediate(terrainStaticGo);
                Object.DestroyImmediate(terrainBodyGo);
                if (mesh != null) Object.DestroyImmediate(mesh);
                if (degenerateMesh != null) Object.DestroyImmediate(degenerateMesh);
                if (td != null) Object.DestroyImmediate(td);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplementedForColliderGeometryHolder()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredGeomTest");
            try
            {
                var box = go.AddComponent<BoxCollider>();
                int before = StubHits("UnityEngine.Collider.GeometryHolder");
                var holder = box.GeometryHolder;
                Assert.Equal(default(GeometryHolder), holder);
                Assert.Equal(before + 1, StubHits("UnityEngine.Collider.GeometryHolder"));
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
