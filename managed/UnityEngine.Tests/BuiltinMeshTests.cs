using Xunit;

namespace UnityEngine.Tests
{
    public class BuiltinMeshTests
    {
        /// <summary>Every triangle faces away from the center (Unity's fronts wind clockwise, which
        /// makes Cross(b - a, c - a) the outward normal).</summary>
        static void AssertOutward(Mesh mesh, Vector3 center)
        {
            var v = mesh.vertices;
            var t = mesh.triangles;
            for (int i = 0; i < t.Length; i += 3)
            {
                var a = v[t[i]];
                var b = v[t[i + 1]];
                var c = v[t[i + 2]];
                var face = Vector3.Cross(b - a, c - a);
                var centroid = (a + b + c) / 3f;
                Assert.True(Vector3.Dot(face, centroid - center) > 0f, $"{mesh.name} triangle {i / 3} faces inwards");
            }
        }

        [Theory]
        [InlineData("Cube", 1f, 1f)]
        [InlineData("Sphere", 1f, 1f)]
        [InlineData("Capsule", 1f, 2f)]
        [InlineData("Cylinder", 1f, 2f)]
        public void SolidsHaveUnitysSizesAndFaceOutwards(string name, float width, float height)
        {
            var mesh = BuiltinMeshes.Create(name);
            Assert.Equal(width, mesh.bounds.size.x, 3);
            Assert.Equal(height, mesh.bounds.size.y, 3);
            Assert.Equal(Vector3.zero, mesh.bounds.center);
            AssertOutward(mesh, Vector3.zero);
            Assert.Equal(mesh.vertexCount, mesh.normals.Length);
        }

        [Fact]
        public void PlaneAndQuadFaceTheirWays()
        {
            var plane = BuiltinMeshes.Create("Plane");
            Assert.Equal(121, plane.vertexCount);
            Assert.Equal(200, plane.triangles.Length / 3);
            Assert.Equal(10f, plane.bounds.size.x, 3);
            AssertOutward(plane, Vector3.down);
            var quad = BuiltinMeshes.Create("Quad");
            Assert.Equal(4, quad.vertexCount);
            AssertOutward(quad, Vector3.forward);
            using (new BuiltinPathTable().Default(10202, "Cube.fbx", "Cube", 43))
                Assert.NotNull(Resources.GetBuiltinResource<Mesh>("Cube.fbx"));
        }

        [Fact]
        public void CubeHasUnityNonOverlappingLightmapUv2AndPlaneQuadHaveNone()
        {
            var cube = BuiltinMeshes.Create("Cube");
            Assert.Equal(24, cube.vertexCount);
            Assert.Equal(36, cube.triangles.Length);
            var uv2 = cube.uv2;
            Assert.Equal(24, uv2.Length);

            // Each of the 6 faces occupies its own non-overlapping lightmap chart in [0, 1]^2.
            var t = cube.triangles;
            var faceBounds = new (float MinU, float MaxU, float MinV, float MaxV)[6];
            for (int f = 0; f < 6; f++)
            {
                float minU = float.PositiveInfinity, maxU = float.NegativeInfinity;
                float minV = float.PositiveInfinity, maxV = float.NegativeInfinity;
                for (int k = 0; k < 6; k++)
                {
                    var p = uv2[t[f * 6 + k]];
                    Assert.InRange(p.x, 0f, 1f);
                    Assert.InRange(p.y, 0f, 1f);
                    if (p.x < minU) minU = p.x;
                    if (p.x > maxU) maxU = p.x;
                    if (p.y < minV) minV = p.y;
                    if (p.y > maxV) maxV = p.y;
                }
                Assert.InRange(maxU - minU, 0.25f, 0.35f);
                Assert.InRange(maxV - minV, 0.25f, 0.35f);
                faceBounds[f] = (minU, maxU, minV, maxV);
            }
            for (int a = 0; a < 6; a++)
            for (int b = a + 1; b < 6; b++)
            {
                bool separatedU = faceBounds[a].MaxU < faceBounds[b].MinU || faceBounds[b].MaxU < faceBounds[a].MinU;
                bool separatedV = faceBounds[a].MaxV < faceBounds[b].MinV || faceBounds[b].MaxV < faceBounds[a].MinV;
                Assert.True(separatedU || separatedV, $"Cube lightmap uv2 charts for faces {a} and {b} overlap");
            }

            // Unity 6000.0.71f1 Plane and Quad have no uv2 channel.
            Assert.Empty(BuiltinMeshes.Create("Plane").uv2);
            Assert.Empty(BuiltinMeshes.Create("Quad").uv2);
        }
    }
}
