using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unity.Collections;
using UnityEngine.Rendering;
using UnityEngine.U2D;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class SkinnedMeshAndVertexBufferPerfTests
    {
        readonly ITestOutputHelper m_Output;

        public SkinnedMeshAndVertexBufferPerfTests(ITestOutputHelper output) => m_Output = output;

        [StructLayout(LayoutKind.Sequential)]
        struct InterleavedVertex
        {
            public Vector3 Position;
            public Vector3 Normal;
            public Vector4 Tangent;
            public Color32 Color;
            public Vector2 UV0;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static long MeasureAlloc(Action action, int iterations = 8)
        {
            action();
            action();
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) action();
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        static readonly VertexAttributeDescriptor[] s_InterleavedLayout =
        {
            new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3, 0),
            new VertexAttributeDescriptor(VertexAttribute.Normal, VertexAttributeFormat.Float32, 3, 0),
            new VertexAttributeDescriptor(VertexAttribute.Tangent, VertexAttributeFormat.Float32, 4, 0),
            new VertexAttributeDescriptor(VertexAttribute.Color, VertexAttributeFormat.UNorm8, 4, 0),
            new VertexAttributeDescriptor(VertexAttribute.TexCoord0, VertexAttributeFormat.Float32, 2, 0),
        };

        // ------------------------------------------------------------------ Mesh raw buffer tests

        [Fact]
        public void SetVertexAndIndexBufferDataPartialOffsetsLayoutChangesAndCallerIsolation()
        {
            var mesh = new Mesh();
            var nativeVerts = new NativeArray<InterleavedVertex>(6, Allocator.Temp);
            var nativeIndices = new NativeArray<ushort>(8, Allocator.Temp);
            var nativeLayout = new NativeArray<VertexAttributeDescriptor>(s_InterleavedLayout, Allocator.Temp);
            var nativeSubMeshes = new NativeArray<SubMeshDescriptor>(2, Allocator.Temp);
            try
            {
                for (int i = 0; i < nativeVerts.Length; i++)
                {
                    nativeVerts[i] = new InterleavedVertex
                    {
                        Position = new Vector3(i * 1f, i * 2f, i * 3f),
                        Normal = new Vector3(0f, 1f, 0f),
                        Tangent = new Vector4(1f, 0f, 0f, i % 2 == 0 ? 1f : -1f),
                        Color = new Color32((byte)(10 + i), (byte)(20 + i), (byte)(30 + i), 255),
                        UV0 = new Vector2(i * 0.1f, i * 0.2f),
                    };
                }
                for (int i = 0; i < nativeIndices.Length; i++) nativeIndices[i] = (ushort)(i % 4);

                mesh.SetVertexBufferParams(4, nativeLayout);
                // Write vertices [0..2) from nativeVerts[1..3) and [2..4) from nativeVerts[4..6).
                mesh.SetVertexBufferData(nativeVerts, dataStart: 1, meshBufferStart: 0, count: 2, stream: 0);
                mesh.SetVertexBufferData(nativeVerts, dataStart: 4, meshBufferStart: 2, count: 2, stream: 0);

                // Mutate caller NativeArray after upload: mesh must stay isolated.
                nativeVerts[1] = new InterleavedVertex { Position = new Vector3(999f, 999f, 999f) };
                nativeVerts[4] = new InterleavedVertex { Position = new Vector3(-999f, -999f, -999f) };

                var verts = mesh.vertices;
                var norms = mesh.normals;
                var tans = mesh.tangents;
                var cols = mesh.colors32;
                var uvs = mesh.uv;
                Assert.Equal(new Vector3(1f, 2f, 3f), verts[0]);
                Assert.Equal(new Vector3(2f, 4f, 6f), verts[1]);
                Assert.Equal(new Vector3(4f, 8f, 12f), verts[2]);
                Assert.Equal(new Vector3(5f, 10f, 15f), verts[3]);
                Assert.Equal(Vector3.up, norms[2]);
                Assert.Equal(new Vector4(1f, 0f, 0f, -1f), tans[0]);
                Assert.Equal(new Color32(14, 24, 34, 255), cols[2]);
                Assert.Equal(new Vector2(0.5f, 1.0f), uvs[3]);

                // Partial index buffer uploads across two submeshes.
                mesh.SetIndexBufferParams(6, IndexFormat.UInt16);
                mesh.SetIndexBufferData(nativeIndices, dataStart: 0, meshBufferStart: 0, count: 3);
                mesh.SetIndexBufferData(new ushort[] { 9, 2, 3, 0 }, dataStart: 1, meshBufferStart: 3, count: 3);
                nativeIndices[0] = 3;

                nativeSubMeshes[0] = new SubMeshDescriptor(0, 3, MeshTopology.Triangles);
                nativeSubMeshes[1] = new SubMeshDescriptor(3, 3, MeshTopology.Triangles);
                mesh.SetSubMeshes(nativeSubMeshes);

                Assert.Equal(new[] { 0, 1, 2 }, mesh.GetIndices(0));
                Assert.Equal(new[] { 2, 3, 0 }, mesh.GetIndices(1));

                // Partial update of submesh 1 indices only via List<ushort> with offset.
                var listIndices = new List<ushort> { 0, 3, 1, 0 };
                mesh.SetIndexBufferData(listIndices, dataStart: 1, meshBufferStart: 3, count: 3);
                listIndices[1] = 2;
                Assert.Equal(new[] { 0, 1, 2 }, mesh.GetIndices(0));
                Assert.Equal(new[] { 3, 1, 0 }, mesh.GetIndices(1));

                // Layout change preserves positions and updates channels cleanly.
                mesh.SetVertexBufferParams(4,
                    new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3, 0),
                    new VertexAttributeDescriptor(VertexAttribute.TexCoord0, VertexAttributeFormat.Float32, 4, 1));
                Assert.False(mesh.HasVertexAttribute(VertexAttribute.Normal));
                Assert.False(mesh.HasVertexAttribute(VertexAttribute.Color));
                Assert.Equal(4, mesh.GetVertexAttributeDimension(VertexAttribute.TexCoord0));
                Assert.Equal(new Vector3(1f, 2f, 3f), mesh.vertices[0]);

                // Negative meshBufferStart and out-of-range offsets must throw cleanly.
                Assert.Throws<ArgumentException>(() => mesh.SetVertexBufferData(new Vector3[1], 0, -1, 1, 0));
                Assert.Throws<ArgumentException>(() => mesh.SetVertexBufferData(new Vector3[2], 0, 3, 2, 0));
                Assert.Throws<ArgumentException>(() => mesh.SetIndexBufferData(new ushort[1], 0, -1, 1));
                Assert.Throws<ArgumentException>(() => mesh.SetIndexBufferData(new ushort[2], 0, 5, 2));
                Assert.Throws<ArgumentOutOfRangeException>(() => mesh.SetVertexBufferData(new Vector3[2], int.MaxValue, 0, 1, 0));

                // Regression: unaligned partial write creating a PackedChannel on Position, then Clear(true)
                // and grow via SetVertexBufferParams followed by partial aligned SetVertexBufferData must
                // invalidate stale/undersized PackedChannel without OOB or null deref.
                mesh.SetVertexBufferParams(2, new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3, 0));
                mesh.SetVertexBufferData(new byte[] { 0, 0, 0x80, 0x3f }, 0, 4, 4, 0); // unaligned partial write
                mesh.Clear(true);
                mesh.SetVertexBufferParams(2, new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3, 0));
                mesh.SetVertexBufferData(new[] { new Vector3(7f, 8f, 9f) }, 0, 1, 1, 0);
                Assert.Equal(new Vector3(7f, 8f, 9f), mesh.vertices[1]);

                mesh.SetVertexBufferData(new byte[] { 0, 0, 0x80, 0x3f }, 0, 4, 4, 0); // recreate PackedChannel at len 2
                mesh.SetVertexBufferParams(5, new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3, 0));
                mesh.SetVertexBufferData(new[] { new Vector3(11f, 12f, 13f) }, 0, 4, 1, 0); // write into grown tail
                Assert.Equal(new Vector3(11f, 12f, 13f), mesh.vertices[4]);
            }
            finally
            {
                nativeSubMeshes.Dispose();
                nativeLayout.Dispose();
                nativeIndices.Dispose();
                nativeVerts.Dispose();
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void RawVertexAndIndexBufferSteadyStateUpdatesAllocateZeroBytes()
        {
            const int vertexCount = 512;
            const int indexCount = 768;
            var mesh = new Mesh();
            var nativeLayout = new NativeArray<VertexAttributeDescriptor>(s_InterleavedLayout, Allocator.Temp);
            var nativeVerts = new NativeArray<InterleavedVertex>(vertexCount, Allocator.Temp);
            var nativeIndices16 = new NativeArray<ushort>(indexCount, Allocator.Temp);
            var nativeIndices32 = new NativeArray<uint>(indexCount, Allocator.Temp);
            var nativeSubMeshes = new NativeArray<SubMeshDescriptor>(1, Allocator.Temp);
            var managedVerts = new InterleavedVertex[vertexCount];
            var listVerts = new List<InterleavedVertex>(vertexCount);
            var listSubMeshes = new List<SubMeshDescriptor> { new SubMeshDescriptor(0, indexCount, MeshTopology.Triangles) };
            var attrScratch = new List<VertexAttributeDescriptor>(8);
            try
            {
                for (int i = 0; i < vertexCount; i++)
                {
                    var v = new InterleavedVertex
                    {
                        Position = new Vector3(i, i * 0.5f, 0f),
                        Normal = Vector3.up,
                        Tangent = new Vector4(1f, 0f, 0f, 1f),
                        Color = new Color32(255, 128, 64, 255),
                        UV0 = new Vector2(0.25f, 0.75f),
                    };
                    nativeVerts[i] = v;
                    managedVerts[i] = v;
                    listVerts.Add(v);
                }
                for (int i = 0; i < indexCount; i++)
                {
                    ushort idx = (ushort)(i % vertexCount);
                    nativeIndices16[i] = idx;
                    nativeIndices32[i] = idx;
                }
                nativeSubMeshes[0] = new SubMeshDescriptor(0, indexCount, MeshTopology.Triangles);

                mesh.SetVertexBufferParams(vertexCount, nativeLayout);
                mesh.SetIndexBufferParams(indexCount, IndexFormat.UInt16);
                mesh.SetSubMeshes(nativeSubMeshes);

                long alloc16 = MeasureAlloc(() =>
                {
                    mesh.SetVertexBufferParams(vertexCount, nativeLayout);
                    mesh.SetVertexBufferData(nativeVerts, 0, 0, vertexCount, 0);
                    mesh.SetVertexBufferData(managedVerts, 0, 0, vertexCount, 0);
                    mesh.SetVertexBufferData(listVerts, 0, 0, vertexCount, 0);
                    mesh.SetIndexBufferParams(indexCount, IndexFormat.UInt16);
                    mesh.SetIndexBufferData(nativeIndices16, 0, 0, indexCount);
                    mesh.SetSubMeshes(nativeSubMeshes);
                    mesh.SetSubMeshes(listSubMeshes);
                    _ = mesh.vertexAttributeCount;
                    _ = mesh.GetVertexBufferStride(0);
                    _ = mesh.GetVertexAttributeOffset(VertexAttribute.TexCoord0);
                    mesh.GetVertexAttributes(attrScratch);
                });
                Assert.Equal(0L, alloc16);

                // UInt32 index buffer + DontValidateIndices bulk path also allocates 0 bytes.
                mesh.SetIndexBufferParams(indexCount, IndexFormat.UInt32);
                mesh.SetSubMeshes(nativeSubMeshes);
                long alloc32 = MeasureAlloc(() =>
                {
                    mesh.SetIndexBufferParams(indexCount, IndexFormat.UInt32);
                    mesh.SetIndexBufferData(nativeIndices32, 0, 0, indexCount, MeshUpdateFlags.DontValidateIndices);
                    mesh.SetIndexBufferData(nativeIndices32, 0, 0, indexCount, MeshUpdateFlags.Default);
                });
                Assert.Equal(0L, alloc32);
            }
            finally
            {
                nativeSubMeshes.Dispose();
                nativeIndices32.Dispose();
                nativeIndices16.Dispose();
                nativeVerts.Dispose();
                nativeLayout.Dispose();
                Object.DestroyImmediate(mesh);
            }
        }

        // ------------------------------------------------------------------ SkinnedMeshRenderer tests

        static (GameObject root, Transform[] bones, Mesh mesh, SkinnedMeshRenderer smr) BuildSkinnedRig(
            int vertexCount, int boneCount, bool withBlendShapes)
        {
            var root = new GameObject("smr-rig");
            var bones = new Transform[boneCount];
            var bindposes = new Matrix4x4[boneCount];
            for (int b = 0; b < boneCount; b++)
            {
                var bone = new GameObject($"bone-{b}").transform;
                bone.SetParent(b == 0 ? root.transform : bones[b - 1], false);
                bone.localPosition = new Vector3(0f, 1f, 0f);
                bones[b] = bone;
                bindposes[b] = bone.worldToLocalMatrix;
            }

            var verts = new Vector3[vertexCount];
            var norms = new Vector3[vertexCount];
            var tans = new Vector4[vertexCount];
            var uvs = new Vector2[vertexCount];
            var cols = new Color[vertexCount];
            var weights = new BoneWeight[vertexCount];
            int triCount = Math.Max(3, (vertexCount / 3) * 3);
            var tris = new int[triCount];

            for (int i = 0; i < vertexCount; i++)
            {
                verts[i] = new Vector3((i % 17) * 0.1f, (i % 29) * 0.1f, (i % 7) * 0.1f);
                norms[i] = new Vector3(0.3f, 0.4f, 0.8660254f).normalized;
                tans[i] = new Vector4(1f, 0f, 0f, (i & 1) == 0 ? 1f : -1f);
                uvs[i] = new Vector2(i * 0.01f, 1f - i * 0.01f);
                cols[i] = new Color(1.5f, 0.25f, 0.75f, 1f);
                int b0 = i % boneCount;
                int b1 = (i + 1) % boneCount;
                int b2 = (i + 2) % boneCount;
                int b3 = (i + 3) % boneCount;
                weights[i] = (i % 4) switch
                {
                    0 => new BoneWeight { boneIndex0 = b0, weight0 = 1f },
                    1 => new BoneWeight { boneIndex0 = b0, weight0 = 0.6f, boneIndex1 = b1, weight1 = 0.4f },
                    2 => new BoneWeight { boneIndex0 = b0, weight0 = 0.5f, boneIndex1 = b1, weight1 = 0.3f, boneIndex2 = b2, weight2 = 0.2f },
                    _ => new BoneWeight { boneIndex0 = b0, weight0 = 0.4f, boneIndex1 = b1, weight1 = 0.3f, boneIndex2 = b2, weight2 = 0.2f, boneIndex3 = b3, weight3 = 0.1f },
                };
            }
            for (int i = 0; i < triCount; i++) tris[i] = i % vertexCount;

            var mesh = new Mesh
            {
                vertices = verts,
                normals = norms,
                tangents = tans,
                uv = uvs,
                colors = cols,
                boneWeights = weights,
                bindposes = bindposes,
            };
            mesh.SetTriangles(tris, 0);

            if (withBlendShapes)
            {
                var dv1 = new Vector3[vertexCount];
                var dn1 = new Vector3[vertexCount];
                var dt1 = new Vector3[vertexCount];
                var dv2 = new Vector3[vertexCount];
                for (int i = 0; i < vertexCount; i++)
                {
                    dv1[i] = new Vector3(0.1f, 0.2f, 0.3f);
                    dn1[i] = new Vector3(0f, 0.1f, 0f);
                    dt1[i] = new Vector3(0.05f, 0f, 0f);
                    dv2[i] = new Vector3(0.4f, 0.5f, 0.6f);
                }
                mesh.AddBlendShapeFrame("Smile", 50f, dv1, dn1, dt1);
                mesh.AddBlendShapeFrame("Smile", 100f, dv2, dn1, null);
            }

            var smr = root.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = mesh;
            smr.bones = bones;
            smr.rootBone = bones[0];
            smr.updateWhenOffscreen = true;
            return (root, bones, mesh, smr);
        }

        [Fact]
        public void SkinnedMeshDirtySkipAndInvalidationControlsAreExact()
        {
            var (root, bones, mesh, smr) = BuildSkinnedRig(32, 4, withBlendShapes: true);
            var secondMesh = (Mesh)Object.Instantiate(mesh);
            try
            {
                // Initial skinning pass.
                SkinnedMeshTests.NextSkinningFrame();
                var drawn = smr.DrawGeometry(out _);
                int v0 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 1: Static pose across frames skips redundant skinning and keeps m_Dirty false.
                SkinnedMeshTests.NextSkinningFrame();
                Assert.Same(drawn, smr.DrawGeometry(out _));
                Assert.Equal(v0, drawn.m_PositionsVersion);
                Assert.False(drawn.m_Dirty);

                // Control 2: Moving a bone invalidates cache and updates vertices.
                var beforePos = drawn.vertices[1];
                bones[1].localPosition += new Vector3(3f, 0f, 0f);
                SkinnedMeshTests.NextSkinningFrame();
                Assert.Same(drawn, smr.DrawGeometry(out _));
                Assert.NotEqual(v0, drawn.m_PositionsVersion);
                Assert.True(drawn.m_Dirty);
                Assert.NotEqual(beforePos, drawn.vertices[1]);
                int v1 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 3: Changing blendshape weight invalidates cache.
                var beforeBlend = drawn.vertices[0];
                smr.SetBlendShapeWeight(0, 75f);
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);
                Assert.NotEqual(v1, drawn.m_PositionsVersion);
                Assert.NotEqual(beforeBlend, drawn.vertices[0]);
                int v2 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 4: Changing SkinQuality invalidates cache.
                var beforeQual = drawn.vertices[3];
                smr.quality = SkinQuality.Bone1;
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);
                Assert.NotEqual(v2, drawn.m_PositionsVersion);
                Assert.NotEqual(beforeQual, drawn.vertices[3]);
                int v3 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 5: Mutating source mesh vertices in-place invalidates cache.
                var editedVerts = mesh.vertices;
                editedVerts[0] += new Vector3(0f, 5f, 0f);
                mesh.SetVertices(editedVerts);
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);
                Assert.NotEqual(v3, drawn.m_PositionsVersion);
                int v4 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 6: Mutating source mesh bindposes invalidates cache.
                var editedPoses = mesh.bindposes;
                editedPoses[0] = Matrix4x4.Translate(new Vector3(0f, 0f, 4f)) * editedPoses[0];
                mesh.bindposes = editedPoses;
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);
                Assert.NotEqual(v4, drawn.m_PositionsVersion);
                int v5 = drawn.m_PositionsVersion;
                drawn.m_Dirty = false;

                // Control 7: Changing rootBone in rooted (GetVertexBuffer) mode invalidates cache,
                // and a static pass in rooted mode still refreshes the GPU vertex buffer to overwrite
                // any external GPU writes (tests/projects/renderapi followup.skin.nextFrame).
                using (smr.GetVertexBuffer()) { }
                SkinnedMeshTests.NextSkinningFrame();
                var rootedMesh = smr.DrawGeometry(out _);
                int vRoot = rootedMesh.m_PositionsVersion;
                rootedMesh.Sync();
                SkinnedMeshTests.NextSkinningFrame();
                Assert.Same(rootedMesh, smr.DrawGeometry(out _));
                Assert.Equal(vRoot, rootedMesh.m_PositionsVersion);
                Assert.True(rootedMesh.HasPendingGraphicsVertexUpload);
                var beforeRoot = rootedMesh.vertices[0];
                smr.rootBone = bones[2];
                SkinnedMeshTests.NextSkinningFrame();
                smr.DrawGeometry(out _);
                Assert.NotEqual(beforeRoot, rootedMesh.vertices[0]);

                // Control 8: Alternating motion vector buffers re-skins cleanly when pose stops moving.
                smr.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                bones[1].localPosition += new Vector3(1f, 0f, 0f);
                SkinnedMeshTests.NextSkinningFrame();
                var posAtMove = smr.m_Skinned.vertices[1];
                smr.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                // No bone movement on next pass, but buffers alternate: new m_Skinned must match posAtMove, not older T-2.
                SkinnedMeshTests.NextSkinningFrame();
                Assert.Equal(posAtMove, smr.m_Skinned.vertices[1]);

                // Control 9: Swapping sharedMesh invalidates cache.
                smr.sharedMesh = secondMesh;
                SkinnedMeshTests.NextSkinningFrame();
                var swapped = smr.DrawGeometry(out _);
                Assert.NotSame(rootedMesh, swapped);
                Assert.NotEqual(v5, swapped.m_PositionsVersion);

                // Control 10 (P2): Updating source mesh indices on a rooted skin with active GPU buffers
                // marks GPU index buffer dirty so SyncGraphicsBuffers refreshes index count and data.
                using (var idxBefore = swapped.GetIndexBuffer())
                {
                    Assert.Equal(secondMesh.GetTriangles(0).Length, idxBefore.count);
                }
                secondMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                SkinnedMeshTests.NextSkinningFrame();
                swapped = smr.DrawGeometry(out _);
                using (var idxAfter = swapped.GetIndexBuffer())
                {
                    Assert.Equal(3, idxAfter.count);
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(secondMesh);
            }
        }

        [Fact]
        public void SkinnedMeshParityAcrossFixedAndUnlimitedBoneWeightsAndBakeMesh()
        {
            var (root, bones, mesh, smr) = BuildSkinnedRig(16, 6, withBlendShapes: true);
            var baked = new Mesh();
            var prevQuality = QualitySettings.skinWeights;
            try
            {
                root.transform.position = new Vector3(2f, -1f, 0.5f);
                root.transform.rotation = Quaternion.Euler(10f, 20f, 30f);
                root.transform.localScale = new Vector3(2f, 1.5f, 0.5f);
                bones[1].localRotation = Quaternion.Euler(0f, 0f, 45f);
                bones[2].localPosition = new Vector3(0.5f, 1.2f, -0.3f);
                smr.SetBlendShapeWeight(0, 60f);

                // Verify Bone1, Bone2, Bone4 and BakeMesh(useScale: false / true) produce exact math.
                foreach (var q in new[] { SkinQuality.Bone1, SkinQuality.Bone2, SkinQuality.Bone4 })
                {
                    smr.quality = q;
                    SkinnedMeshTests.NextSkinningFrame();
                    var drawn = smr.DrawGeometry(out var drawModel);
                    Assert.Equal(mesh.vertexCount, drawn.vertexCount);
                    Assert.Equal(mesh.normals.Length, drawn.normals.Length);
                    Assert.Equal(mesh.tangents.Length, drawn.tangents.Length);
                    // Verify tangent handedness (w) is preserved across blendshapes and skinning.
                    for (int i = 0; i < mesh.vertexCount; i++)
                        Assert.Equal(mesh.m_Tangents[i].w, drawn.m_Tangents[i].w);

                    smr.BakeMesh(baked, useScale: false);
                    Assert.Equal(mesh.vertexCount, baked.vertexCount);
                    Assert.Equal(mesh.uv, baked.uv);
                    Assert.Equal(mesh.colors[0], baked.colors[0]); // HDR color preserved
                    Assert.Equal(mesh.GetTriangles(0), baked.GetTriangles(0));

                    // Verify BakeMesh(useScale: false) matches TRS(pos, rot, 1)^-1 * worldVertex.
                    var expectedToLocal = Matrix4x4.TRS(root.transform.position, root.transform.rotation, Vector3.one).inverseDoublePrecision;
                    for (int i = 0; i < mesh.vertexCount; i++)
                    {
                        var expected = expectedToLocal.MultiplyPoint3x4(drawModel.MultiplyPoint3x4(drawn.m_Vertices[i]));
                        Assert.True((baked.m_Vertices[i] - expected).sqrMagnitude < 1e-8f);
                    }

                    smr.BakeMesh(baked, useScale: true);
                    var expectedScaled = root.transform.worldToLocalMatrix;
                    for (int i = 0; i < mesh.vertexCount; i++)
                    {
                        var expected = expectedScaled.MultiplyPoint3x4(drawModel.MultiplyPoint3x4(drawn.m_Vertices[i]));
                        Assert.True((baked.m_Vertices[i] - expected).sqrMagnitude < 1e-8f);
                    }
                }

                // Verify unlimited variable BoneWeight1 path (5 bones per vertex).
                QualitySettings.skinWeights = SkinWeights.Unlimited;
                smr.quality = SkinQuality.Auto;
                var counts = new byte[mesh.vertexCount];
                var allWeights = new BoneWeight1[mesh.vertexCount * 5];
                for (int i = 0; i < mesh.vertexCount; i++)
                {
                    counts[i] = 5;
                    allWeights[i * 5 + 0] = new BoneWeight1 { boneIndex = 0, weight = 0.4f };
                    allWeights[i * 5 + 1] = new BoneWeight1 { boneIndex = 1, weight = 0.25f };
                    allWeights[i * 5 + 2] = new BoneWeight1 { boneIndex = 2, weight = 0.15f };
                    allWeights[i * 5 + 3] = new BoneWeight1 { boneIndex = 3, weight = 0.12f };
                    allWeights[i * 5 + 4] = new BoneWeight1 { boneIndex = 4, weight = 0.08f };
                }
                using (var nc = new NativeArray<byte>(counts, Allocator.Temp))
                using (var nw = new NativeArray<BoneWeight1>(allWeights, Allocator.Temp))
                    mesh.SetBoneWeights(nc, nw);
                bones[4].localPosition += new Vector3(10f, 0f, 0f);
                SkinnedMeshTests.NextSkinningFrame();
                var unlimitedPos0 = smr.DrawGeometry(out _).vertices[0];
                smr.quality = SkinQuality.Bone4;
                SkinnedMeshTests.NextSkinningFrame();
                var fourBonePos0 = smr.DrawGeometry(out _).vertices[0];
                Assert.NotEqual(unlimitedPos0, fourBonePos0);

                // Control: self-bake aliasing guard (BakeMesh into sharedMesh does not crash or corrupt).
                var selfTarget = (Mesh)Object.Instantiate(mesh);
                try
                {
                    smr.sharedMesh = selfTarget;
                    smr.BakeMesh(selfTarget, useScale: false);
                    Assert.Equal(mesh.vertexCount, selfTarget.vertexCount);
                }
                finally { Object.DestroyImmediate(selfTarget); }

                // Regression (P1 #2): Mismatched vertex counts across multi-frame blendshapes never read OOB.
                var mismatchMesh = new Mesh { vertices = new Vector3[6], normals = new Vector3[6], tangents = new Vector4[6] };
                try
                {
                    mismatchMesh.AddBlendShapeFrame("M", 50f, new Vector3[6], new Vector3[6], new Vector3[6]);
                    mismatchMesh.vertices = new Vector3[3];
                    mismatchMesh.AddBlendShapeFrame("M", 100f, new Vector3[3], new Vector3[3], new Vector3[3]);
                    mismatchMesh.vertices = new Vector3[6];
                    var vBuf = (Vector3[])mismatchMesh.m_Vertices.Clone();
                    var nBuf = (Vector3[])mismatchMesh.m_Normals.Clone();
                    var tBuf = (Vector4[])mismatchMesh.m_Tangents.Clone();
                    mismatchMesh.AddBlendShapes(new float[] { 75f }, vBuf, nBuf, tBuf);
                    mismatchMesh.AddBlendShapes(new float[] { 120f }, vBuf, nBuf, tBuf);
                }
                finally { Object.DestroyImmediate(mismatchMesh); }

                // Regression (nit #4): BakeMesh on 0-vertex mesh after Clear(true) clears Normal/Tangent attributes.
                var emptyMesh = new Mesh
                {
                    vertices = new[] { Vector3.zero, Vector3.right, Vector3.up },
                    normals = new[] { Vector3.back, Vector3.back, Vector3.back },
                    tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1) },
                };
                var emptyBaked = new Mesh();
                try
                {
                    emptyMesh.Clear(true);
                    smr.sharedMesh = emptyMesh;
                    smr.BakeMesh(emptyBaked, useScale: false);
                    Assert.Equal(0, emptyBaked.vertexCount);
                    Assert.False(emptyBaked.HasVertexAttribute(VertexAttribute.Normal));
                    Assert.False(emptyBaked.HasVertexAttribute(VertexAttribute.Tangent));
                }
                finally
                {
                    Object.DestroyImmediate(emptyBaked);
                    Object.DestroyImmediate(emptyMesh);
                }
            }
            finally
            {
                QualitySettings.skinWeights = prevQuality;
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(baked);
            }
        }

        [Fact]
        public void SkinnedMeshAndBakeMeshSteadyStateAllocateZeroBytes()
        {
            var (root, bones, mesh, smr) = BuildSkinnedRig(256, 8, withBlendShapes: true);
            var baked = new Mesh();
            try
            {
                float angle = 0f;
                // Moving bones + blendshape updates: 0 B steady-state allocation!
                long movingSkinAlloc = MeasureAlloc(() =>
                {
                    angle += 1f;
                    bones[1].localRotation = Quaternion.Euler(0f, 0f, angle);
                    smr.SetBlendShapeWeight(0, (angle % 100f));
                    SkinnedMeshTests.NextSkinningFrame();
                    smr.DrawGeometry(out _);
                });
                Assert.Equal(0L, movingSkinAlloc);

                // Static pose skinning check: 0 B steady-state allocation!
                long staticSkinAlloc = MeasureAlloc(() =>
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    smr.DrawGeometry(out _);
                });
                Assert.Equal(0L, staticSkinAlloc);

                // Repeated BakeMesh into reused target Mesh: 0 B steady-state allocation!
                long bakeAlloc = MeasureAlloc(() =>
                {
                    angle += 1f;
                    bones[2].localRotation = Quaternion.Euler(angle, 0f, 0f);
                    smr.BakeMesh(baked, useScale: false);
                });
                Assert.Equal(0L, bakeAlloc);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(baked);
            }
        }

        [Fact]
        public void SpriteRendererDeformedMeshUpdatesInPlaceWithZeroAllocations()
        {
            var tex = new Texture2D(32, 32);
            var sprite = Sprite.Create(tex, new Rect(0, 0, 32, 32), new Vector2(0.5f, 0.5f), 32f, 0, SpriteMeshType.FullRect);
            var go = new GameObject("deformed-sprite");
            var sr = go.AddComponent<SpriteRenderer>();
            sr.sprite = sprite;
            int vertCount = sprite.vertices.Length;
            var buf = new NativeArray<Vector3>(vertCount, Allocator.Temp);
            try
            {
                for (int i = 0; i < vertCount; i++) buf[i] = new Vector3(i * 0.25f, i * 0.5f, 0f);
                sr.SetDeformableBuffer(buf);
                var mesh1 = sr.DeformedMesh();
                Assert.NotNull(mesh1);
                Assert.Equal(new Vector3(0.25f, 0.5f, 0f), mesh1.m_Vertices[1]);
                int ver1 = mesh1.m_PositionsVersion;

                // Identical buffer skips mesh update completely.
                sr.SetDeformableBuffer(buf);
                var meshSame = sr.DeformedMesh();
                Assert.Same(mesh1, meshSame);
                Assert.Equal(ver1, meshSame.m_PositionsVersion);

                // Animated vertex buffer updates in place with 0 bytes allocated!
                float dx = 0f;
                long animAlloc = MeasureAlloc(() =>
                {
                    dx += 0.1f;
                    buf[1] = new Vector3(0.25f + dx, 0.5f, 0f);
                    sr.SetDeformableBuffer(buf);
                    var drawn = sr.DeformedMesh();
                    Assert.Same(mesh1, drawn);
                });
                Assert.Equal(0L, animAlloc);
                Assert.True(MathF.Abs(mesh1.m_Vertices[1].x - (0.25f + dx)) < 1e-5f);
            }
            finally
            {
                buf.Dispose();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public unsafe void SpriteRendererDeformedMeshWithTangentsUpdatesInPlaceWithZeroAllocations()
        {
            var tex = new Texture2D(32, 32);
            var sprite = Sprite.Create(tex, new Rect(0, 0, 32, 32), new Vector2(0.5f, 0.5f), 32f, 0, SpriteMeshType.FullRect);
            int vertCount = sprite.GetVertexCount();
            var initTan = new NativeArray<Vector4>(vertCount, Allocator.Temp);
            try
            {
                for (int i = 0; i < vertCount; i++) initTan[i] = new Vector4(1f, 0f, 0f, -1f);
                sprite.SetVertexAttribute(VertexAttribute.Tangent, initTan);
            }
            finally { initTan.Dispose(); }
            var go = new GameObject("deformed-sprite-tan");
            var sr = go.AddComponent<SpriteRenderer>();
            sr.sprite = sprite;
            var buf = new NativeArray<byte>(vertCount * 28, Allocator.Temp);
            try
            {
                byte* ptr = (byte*)Unity.Collections.LowLevel.Unsafe.NativeArrayUnsafeUtility.GetUnsafePtr(buf);
                for (int i = 0; i < vertCount; i++)
                {
                    *(Vector3*)(ptr + i * 28) = new Vector3(i * 0.25f, i * 0.5f, 0f);
                    *(Vector4*)(ptr + i * 28 + 12) = new Vector4(1f, 0f, 0f, -1f);
                }
                sr.SetDeformableBuffer(buf);
                var mesh1 = sr.DeformedMesh();
                Assert.NotNull(mesh1);
                Assert.Equal(new Vector3(0f, 0f, -1f), mesh1.m_Normals[1]);
                Assert.Equal(new Vector4(1f, 0f, 0f, -1f), mesh1.m_Tangents[1]);

                float angle = 0f;
                long animAlloc = MeasureAlloc(() =>
                {
                    angle += 0.25f;
                    var t = new Vector4(MathF.Cos(angle), MathF.Sin(angle), 0f, -1f);
                    for (int i = 0; i < vertCount; i++)
                        *(Vector4*)(ptr + i * 28 + 12) = t;
                    sr.SetDeformableBuffer(buf);
                    var drawn = sr.DeformedMesh();
                    Assert.Same(mesh1, drawn);
                });
                Assert.Equal(0L, animAlloc);
                Assert.True(MathF.Abs(mesh1.m_Tangents[1].x - MathF.Cos(angle)) < 1e-5f);
                Assert.True(MathF.Abs(mesh1.m_Tangents[1].y - MathF.Sin(angle)) < 1e-5f);
                Assert.Equal(-1f, mesh1.m_Tangents[1].w);
            }
            finally
            {
                buf.Dispose();
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void SyntheticBenchmarkSkinnedMeshesAndNativeVertexUpload()
        {
            const int rigCount = 50;
            const int vertsPerRig = 2000;
            const int frames = 20;

            var roots = new GameObject[rigCount];
            var bones = new Transform[rigCount][];
            var meshes = new Mesh[rigCount];
            var renderers = new SkinnedMeshRenderer[rigCount];
            var rawMesh = new Mesh();
            var nativeLayout = new NativeArray<VertexAttributeDescriptor>(s_InterleavedLayout, Allocator.Temp);
            var nativeVerts = new NativeArray<InterleavedVertex>(vertsPerRig, Allocator.Temp);
            try
            {
                for (int r = 0; r < rigCount; r++)
                    (roots[r], bones[r], meshes[r], renderers[r]) = BuildSkinnedRig(vertsPerRig, 8, withBlendShapes: false);
                for (int i = 0; i < vertsPerRig; i++)
                    nativeVerts[i] = new InterleavedVertex
                    {
                        Position = new Vector3(i * 0.01f, 0f, 0f),
                        Normal = Vector3.up,
                        Tangent = new Vector4(1f, 0f, 0f, 1f),
                        Color = new Color32(255, 255, 255, 255),
                        UV0 = new Vector2(0.5f, 0.5f),
                    };
                rawMesh.SetVertexBufferParams(vertsPerRig, nativeLayout);

                // Warmup 2 frames.
                for (int w = 0; w < 2; w++)
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    for (int r = 0; r < rigCount; r++)
                    {
                        bones[r][1].localRotation = Quaternion.Euler(0f, 0f, w);
                        renderers[r].DrawGeometry(out _);
                    }
                    rawMesh.SetVertexBufferData(nativeVerts, 0, 0, vertsPerRig, 0);
                }

                // 1. Animated skinning (50 rigs x 2,000 verts = 100,000 verts/frame).
                EmptyAllocationContext();
                long animAllocBefore = GC.GetAllocatedBytesForCurrentThread();
                long animStart = Stopwatch.GetTimestamp();
                for (int f = 0; f < frames; f++)
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    var rot = Quaternion.Euler(0f, 0f, f + 10f);
                    for (int r = 0; r < rigCount; r++)
                    {
                        bones[r][1].localRotation = rot;
                        renderers[r].DrawGeometry(out _);
                    }
                }
                double animMs = Stopwatch.GetElapsedTime(animStart).TotalMilliseconds;
                long animAlloc = GC.GetAllocatedBytesForCurrentThread() - animAllocBefore;

                // 2. Static skinning (50 rigs x 2,000 verts, unchanged pose).
                EmptyAllocationContext();
                long staticAllocBefore = GC.GetAllocatedBytesForCurrentThread();
                long staticStart = Stopwatch.GetTimestamp();
                for (int f = 0; f < frames; f++)
                {
                    SkinnedMeshTests.NextSkinningFrame();
                    for (int r = 0; r < rigCount; r++) renderers[r].DrawGeometry(out _);
                }
                double staticMs = Stopwatch.GetElapsedTime(staticStart).TotalMilliseconds;
                long staticAlloc = GC.GetAllocatedBytesForCurrentThread() - staticAllocBefore;

                // 3. Raw SetVertexBufferData from NativeArray (50 uploads x 2,000 interleaved verts/frame).
                EmptyAllocationContext();
                long uploadAllocBefore = GC.GetAllocatedBytesForCurrentThread();
                long uploadStart = Stopwatch.GetTimestamp();
                for (int f = 0; f < frames; f++)
                    for (int r = 0; r < rigCount; r++)
                        rawMesh.SetVertexBufferData(nativeVerts, 0, 0, vertsPerRig, 0);
                double uploadMs = Stopwatch.GetElapsedTime(uploadStart).TotalMilliseconds;
                long uploadAlloc = GC.GetAllocatedBytesForCurrentThread() - uploadAllocBefore;

                m_Output.WriteLine(
                    $"Synthetic (50x2000 verts, {frames}f): " +
                    $"animatedSkin={animMs / frames:F3} ms/f ({animAlloc} B), " +
                    $"staticSkin={staticMs / frames:F3} ms/f ({staticAlloc} B), " +
                    $"rawUpload={uploadMs / frames:F3} ms/f ({uploadAlloc} B)");

                Assert.Equal(0L, animAlloc);
                Assert.Equal(0L, staticAlloc);
                Assert.Equal(0L, uploadAlloc);
            }
            finally
            {
                nativeVerts.Dispose();
                nativeLayout.Dispose();
                for (int r = 0; r < rigCount; r++)
                {
                    if (roots[r] != null) Object.DestroyImmediate(roots[r]);
                    if (meshes[r] != null) Object.DestroyImmediate(meshes[r]);
                }
                Object.DestroyImmediate(rawMesh);
            }
        }
    }
}
