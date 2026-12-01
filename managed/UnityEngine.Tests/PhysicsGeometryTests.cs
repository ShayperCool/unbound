using System;
using UnityEngine;
using UnityEngine.LowLevelPhysics;
using Xunit;

namespace UnityEngine.Tests
{
    public class PhysicsGeometryTests
    {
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
        public void BoxAndSphereCollidersScaleAbsAndReturnInvalidWhenDisabledOrInactive()
        {
            var go = new GameObject("BoxSphereTest");
            try
            {
                go.transform.localScale = new Vector3(-2f, 3f, -4f);

                var box = go.AddComponent<BoxCollider>();
                box.size = new Vector3(1f, 2f, 3f);
                Assert.Equal(GeometryType.Box, box.GeometryHolder.Type);
                Assert.Equal(new Vector3(1f, 3f, 6f), box.GetGeometry<BoxGeometry>().HalfExtents);

                box.enabled = false;
                Assert.Equal(GeometryType.Invalid, box.GeometryHolder.Type);
                Assert.Throws<InvalidOperationException>(() => box.GetGeometry<BoxGeometry>());
                box.enabled = true;

                var sphere = go.AddComponent<SphereCollider>();
                sphere.radius = 0.7f;
                Assert.Equal(GeometryType.Sphere, sphere.GeometryHolder.Type);
                Assert.Equal(2.8f, sphere.GetGeometry<SphereGeometry>().Radius, 5);

                go.SetActive(false);
                Assert.Equal(GeometryType.Invalid, box.GeometryHolder.Type);
                Assert.Equal(GeometryType.Invalid, sphere.GeometryHolder.Type);

                // Destroyed collider returns Invalid without throwing.
                Object.DestroyImmediate(box);
                Assert.Equal(GeometryType.Invalid, box.GeometryHolder.Type);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CapsuleColliderAndCharacterControllerMatchMeasuredWorldScaling()
        {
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
                cap.radius = 1f;
                cap.height = 0.5f;
                Assert.Equal(5e-6f, cap.GetGeometry<CapsuleGeometry>().HalfLength, 8);

                // CharacterController scales capsule by 0.8f (k_ScaleCoeff).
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

                    // Non-uniform scale uses max(sx, sz) for radius and sy for height.
                    ccGo.transform.localScale = new Vector3(3f, 1f, 2f);
                    var ccNonUniform = cc.GetGeometry<CapsuleGeometry>();
                    Assert.Equal(1.2f, ccNonUniform.Radius, 5);
                    Assert.Equal(5e-6f, ccNonUniform.HalfLength, 8);
                }
                finally
                {
                    Object.DestroyImmediate(ccGo);
                }
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void MeshTerrainAndWheelCollidersReportExpectedGeometryAndInvalidStates()
        {
            var go = new GameObject("MeshTerrainWheelTest");
            Mesh mesh = null;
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

                var tc = go.AddComponent<TerrainCollider>();
                Assert.Equal(GeometryType.Invalid, tc.GeometryHolder.Type);
                td = new TerrainData();
                tc.terrainData = td;
                Assert.Equal(GeometryType.Terrain, tc.GeometryHolder.Type);

                var wc = go.AddComponent<WheelCollider>();
                Assert.Equal(GeometryType.Invalid, wc.GeometryHolder.Type);
            }
            finally
            {
                Object.DestroyImmediate(go);
                if (mesh != null) Object.DestroyImmediate(mesh);
                if (td != null) Object.DestroyImmediate(td);
            }
        }
    }
}
