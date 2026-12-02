using System;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class GraphicsCore2Tests
    {
        static Mesh MakeQuadWithAttributes()
        {
            var m = new Mesh();
            m.vertices = new[]
            {
                new Vector3(0, 0, 0), new Vector3(1, 0, 0),
                new Vector3(1, 1, 0), new Vector3(0, 1, 0),
            };
            m.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
            m.tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1) };
            m.uv = new[] { new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1) };
            m.colors32 = new[]
            {
                new Color32(10, 20, 30, 255), new Color32(40, 50, 60, 255),
                new Color32(70, 80, 90, 255), new Color32(100, 110, 120, 255),
            };
            m.boneWeights = new[]
            {
                new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                new BoneWeight { boneIndex0 = 1, weight0 = 1f },
                new BoneWeight { boneIndex0 = 2, weight0 = 1f },
                new BoneWeight { boneIndex0 = 3, weight0 = 1f },
            };
            m.AddBlendShapeFrame("Smile", 100f,
                new[] { Vector3.up, Vector3.right, Vector3.forward, Vector3.down },
                null, null);
            m.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            return m;
        }

        [Fact]
        public void UnwrapParamSetDefaultsMatchesMeasuredValuesOn6000_0()
        {
            using var pin = TestRelease.Pin("6000.0.71f1");
            UnwrapParam p = new UnwrapParam { angleError = 9f, areaError = 9f, hardAngle = 9f, packMargin = 9f };
            UnwrapParam.SetDefaults(out p);
            Assert.Equal(0.08f, p.angleError);
            Assert.Equal(0.15f, p.areaError);
            Assert.Equal(88f, p.hardAngle);
            Assert.Equal(4f / 1024f, p.packMargin);
            var rv = typeof(UnwrapParam).GetField("recollectVertices", BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.NotNull(rv);
            Assert.Equal(0, rv.GetValue(p));
        }

        [Fact]
        public void SetPerTriangleUV2PreservesSharedVerticesAndSplitsSeamsWithAllAttributes()
        {
            using var pin = TestRelease.Pin("6000.0.71f1");
            var m = MakeQuadWithAttributes();
            try
            {
                var shared = new[]
                {
                    new Vector2(0.1f, 0.2f), new Vector2(0.9f, 0.2f), new Vector2(0.9f, 0.8f),
                    new Vector2(0.1f, 0.2f), new Vector2(0.9f, 0.8f), new Vector2(0.1f, 0.8f),
                };
                Assert.True(MeshUtility.SetPerTriangleUV2(m, shared));
                Assert.Equal(4, m.vertexCount);
                Assert.Equal(4, m.uv2.Length);
                Assert.Equal(new Vector2(0.1f, 0.2f), m.uv2[0]);

                var split = new[]
                {
                    new Vector2(0.0f, 0.0f), new Vector2(0.4f, 0.0f), new Vector2(0.4f, 0.4f),
                    new Vector2(0.6f, 0.6f), new Vector2(1.0f, 1.0f), new Vector2(0.6f, 1.0f),
                };
                Assert.True(MeshUtility.SetPerTriangleUV2(m, split));
                Assert.Equal(6, m.vertexCount);
                Assert.Equal(6, m.normals.Length);
                Assert.Equal(6, m.tangents.Length);
                Assert.Equal(6, m.uv.Length);
                Assert.Equal(6, m.colors32.Length);
                Assert.Equal(6, m.boneWeights.Length);
                Assert.Equal(6, m.uv2.Length);

                var tris = m.triangles;
                var uv2 = m.uv2;
                for (int i = 0; i < 6; i++)
                    Assert.Equal(split[i], uv2[tris[i]]);
                Assert.Equal(0, m.boneWeights[tris[0]].boneIndex0);
                Assert.Equal(0, m.boneWeights[tris[3]].boneIndex0);
                Assert.Equal(2, m.boneWeights[tris[2]].boneIndex0);
                Assert.Equal(2, m.boneWeights[tris[4]].boneIndex0);

                var dv = new Vector3[m.vertexCount];
                m.GetBlendShapeFrameVertices(0, 0, dv, null, null);
                Assert.Equal(Vector3.up, dv[tris[0]]);
                Assert.Equal(Vector3.up, dv[tris[3]]);
                Assert.Equal(Vector3.forward, dv[tris[2]]);
                Assert.Equal(Vector3.forward, dv[tris[4]]);

                Assert.Throws<ArgumentNullException>(() => MeshUtility.SetPerTriangleUV2(null, shared));
                Assert.Throws<ArgumentNullException>(() => MeshUtility.SetPerTriangleUV2(m, null));
                Assert.False(MeshUtility.SetPerTriangleUV2(m, new Vector2[3]));
            }
            finally { UnityEngine.Object.DestroyImmediate(m); }

            var skinned = MakeQuadWithAttributes();
            var counts = new Unity.Collections.NativeArray<byte>(new byte[] { 1, 2, 1, 1 }, Unity.Collections.Allocator.Temp);
            var weights = new Unity.Collections.NativeArray<BoneWeight1>(new[]
            {
                new BoneWeight1 { boneIndex = 10, weight = 1f },
                new BoneWeight1 { boneIndex = 20, weight = 0.6f },
                new BoneWeight1 { boneIndex = 21, weight = 0.4f },
                new BoneWeight1 { boneIndex = 30, weight = 1f },
                new BoneWeight1 { boneIndex = 40, weight = 1f },
            }, Unity.Collections.Allocator.Temp);
            try
            {
                skinned.SetBoneWeights(counts, weights);
                var split = new[]
                {
                    new Vector2(0.0f, 0.0f), new Vector2(0.4f, 0.0f), new Vector2(0.4f, 0.4f),
                    new Vector2(0.6f, 0.6f), new Vector2(1.0f, 1.0f), new Vector2(0.6f, 1.0f),
                };
                Assert.True(MeshUtility.SetPerTriangleUV2(skinned, split));
                Assert.Equal(6, skinned.vertexCount);
                var outCounts = skinned.GetBonesPerVertex();
                var outWeights = skinned.GetAllBoneWeights();
                Assert.Equal(6, outCounts.Length);
                Assert.Equal(7, outWeights.Length);
                Assert.Equal(1, outCounts[0]);
                Assert.Equal(2, outCounts[1]);
                Assert.Equal(1, outCounts[4]);
                Assert.Equal(1, outCounts[5]);
                Assert.Equal(10, outWeights[5].boneIndex);
                Assert.Equal(30, outWeights[6].boneIndex);
            }
            finally
            {
                counts.Dispose();
                weights.Dispose();
                UnityEngine.Object.DestroyImmediate(skinned);
            }
        }

        [Fact]
        public void UnwrappingValidationThrowsExpectedExceptions()
        {
            using var pin = TestRelease.Pin("6000.0.71f1");
            Assert.Throws<ArgumentNullException>(() => Unwrapping.GeneratePerTriangleUV(null));
            Assert.Throws<ArgumentNullException>(() => Unwrapping.GenerateSecondaryUVSet(null));

            var empty = new Mesh();
            var lines = new Mesh();
            try
            {
                Assert.Throws<UnityException>(() => Unwrapping.GeneratePerTriangleUV(empty));
                Assert.Throws<UnityException>(() => Unwrapping.GenerateSecondaryUVSet(empty));

                lines.vertices = new[] { Vector3.zero, Vector3.right };
                lines.SetIndices(new[] { 0, 1 }, MeshTopology.Lines, 0);
                Assert.Throws<UnityException>(() => Unwrapping.GeneratePerTriangleUV(lines));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(empty);
                UnityEngine.Object.DestroyImmediate(lines);
            }
        }

        [Fact]
        public void ConvertToEquirectValidationAndActiveRtState()
        {
            using var pin = TestRelease.Pin("6000.0.71f1");
            var prev = RenderTexture.active;
            var cube = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
            var eq = new RenderTexture(16, 8, 0, RenderTextureFormat.ARGB32);
            var tex2d = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32);
            try
            {
                Assert.Throws<ArgumentNullException>(() => cube.ConvertToEquirect(null));
                Assert.Throws<ArgumentException>(() => tex2d.ConvertToEquirect(eq));
                Assert.Throws<ArgumentException>(() => cube.ConvertToEquirect(cube));
                Assert.Throws<ArgumentException>(() => cube.ConvertToEquirect(eq, (Camera.MonoOrStereoscopicEye)99));

                Assert.False(eq.IsCreated());
                cube.ConvertToEquirect(eq);
                Assert.True(eq.IsCreated());
                Assert.Same(eq, RenderTexture.active);
            }
            finally
            {
                RenderTexture.active = prev;
                UnityEngine.Object.DestroyImmediate(cube);
                UnityEngine.Object.DestroyImmediate(eq);
                UnityEngine.Object.DestroyImmediate(tex2d);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            static int HitsOf(string key)
            {
                foreach (var kv in Stubs.HitReport())
                    if (kv.Key == key) return kv.Value;
                return 0;
            }
            string[] keys =
            {
                "UnityEditor.UnwrapParam.SetDefaults",
                "UnityEditor.Unwrapping.GeneratePerTriangleUV",
                "UnityEditor.Unwrapping.GenerateSecondaryUVSet",
                "UnityEditor.MeshUtility.SetPerTriangleUV2",
                "UnityEngine.RenderTexture.ConvertToEquirect",
            };
            foreach (var k in keys) Stubs.Forget(k);

            var prev = RenderTexture.active;
            var cube = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
            var eq = new RenderTexture(16, 8, 0, RenderTextureFormat.ARGB32);
            var quad = MakeQuadWithAttributes();
            try
            {
                UnwrapParam.SetDefaults(out var p);
                Assert.Equal(0f, p.hardAngle);
                Assert.Empty(Unwrapping.GeneratePerTriangleUV(quad));
                Assert.False(Unwrapping.GenerateSecondaryUVSet(quad));
                Assert.False(MeshUtility.SetPerTriangleUV2(quad, new Vector2[6]));
                cube.ConvertToEquirect(eq);
                Assert.False(eq.IsCreated());

                foreach (var k in keys)
                    Assert.True(HitsOf(k) > 0, $"Expected Stubs.NotImplemented hit for {k} on unmeasured release");
            }
            finally
            {
                RenderTexture.active = prev;
                UnityEngine.Object.DestroyImmediate(cube);
                UnityEngine.Object.DestroyImmediate(eq);
                UnityEngine.Object.DestroyImmediate(quad);
            }
        }
    }
}
