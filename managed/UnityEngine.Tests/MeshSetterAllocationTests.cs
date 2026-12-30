using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using Unity.Collections;
using UnityEngine.Rendering;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    public sealed class MeshSetterAllocationTests
    {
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

        [Fact]
        public void SettersPreserveExactValuesAndIsolateCallerMutations()
        {
            var mesh = new Mesh();
            try
            {
                var verts = new List<Vector3> { new(0, 0, 0), new(1, 0, 0), new(1, 1, 0), new(0, 1, 0) };
                var norms = new List<Vector3> { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                var tans = new List<Vector4> { new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1) };
                var cols32 = new List<Color32> { new(10, 20, 30, 40), new(50, 60, 70, 80), new(90, 100, 110, 120), new(130, 140, 150, 160) };
                var uv0 = new Vector2[] { new(0, 0), new(1, 0), new(1, 1), new(0, 1) };
                var uv1 = new List<Vector3> { new(1, 2, 3), new(4, 5, 6), new(7, 8, 9), new(10, 11, 12) };
                var uv2 = new Vector4[] { new(1, 2, 3, 4), new(5, 6, 7, 8), new(9, 10, 11, 12), new(13, 14, 15, 16) };
                var tris = new List<int> { 0, 1, 2, 0, 2, 3 };

                mesh.SetVertices(verts);
                mesh.SetNormals(norms);
                mesh.SetTangents(tans);
                mesh.SetColors(cols32);
                mesh.SetUVs(0, uv0);
                mesh.SetUVs(1, uv1);
                mesh.SetUVs(2, uv2);
                mesh.SetTriangles(tris, 0);

                // Mutate every caller buffer after setting.
                verts[0] = new Vector3(99, 99, 99);
                norms[0] = Vector3.up;
                tans[0] = Vector4.zero;
                cols32[0] = new Color32(255, 255, 255, 255);
                uv0[0] = new Vector2(9, 9);
                uv1[0] = new Vector3(9, 9, 9);
                uv2[0] = new Vector4(9, 9, 9, 9);
                tris[0] = 3;

                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(new Vector3(0, 0, 0), mesh.vertices[0]);
                Assert.Equal(Vector3.back, mesh.normals[0]);
                Assert.Equal(new Vector4(1, 0, 0, 1), mesh.tangents[0]);
                Assert.Equal(new Color32(10, 20, 30, 40), mesh.colors32[0]);
                Assert.Equal(new Vector2(0, 0), mesh.uv[0]);

                var outUv1 = new List<Vector3>();
                var outUv2 = new List<Vector4>();
                mesh.GetUVs(1, outUv1);
                mesh.GetUVs(2, outUv2);
                Assert.Equal(new Vector3(1, 2, 3), outUv1[0]);
                Assert.Equal(new Vector4(1, 2, 3, 4), outUv2[0]);
                Assert.Equal(new[] { 0, 1, 2, 0, 2, 3 }, mesh.GetTriangles(0));

                // Mutate arrays returned by getters: internal mesh storage must stay isolated.
                var gotVerts = mesh.vertices;
                gotVerts[1] = new Vector3(-5, -5, -5);
                var gotUv = mesh.uv;
                gotUv[1] = new Vector2(-1, -1);
                var gotTris = mesh.GetTriangles(0);
                gotTris[1] = 3;

                Assert.Equal(new Vector3(1, 0, 0), mesh.vertices[1]);
                Assert.Equal(new Vector2(1, 0), mesh.uv[1]);
                Assert.Equal(1, mesh.GetTriangles(0)[1]);

                // Float colors (including HDR values > 1) preserve precision and caller isolation.
                var hdrColors = new[] { new Color(2.5f, 0.25f, 0.5f, 1f), Color.green, Color.blue, Color.white };
                mesh.SetColors(hdrColors);
                hdrColors[0] = Color.black;
                Assert.Equal(new Color(2.5f, 0.25f, 0.5f, 1f), mesh.colors[0]);
                var outColors = new List<Color>();
                mesh.GetColors(outColors);
                Assert.Equal(new Color(2.5f, 0.25f, 0.5f, 1f), outColors[0]);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        [Fact]
        public void ShrinkGrowAndClearPreserveExactLengthsAndLayout()
        {
            var mesh = new Mesh();
            try
            {
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.one });
                mesh.SetUVs(0, new[] { Vector2.zero, Vector2.right, Vector2.up, Vector2.one });
                mesh.SetColors(new[] { new Color32(1, 2, 3, 4), new Color32(5, 6, 7, 8), new Color32(9, 10, 11, 12), new Color32(13, 14, 15, 16) });
                mesh.SetTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 0);

                // Clear keeping vertex layout: channels stay present with length 0.
                mesh.Clear(true);
                Assert.Equal(0, mesh.vertexCount);
                Assert.Empty(mesh.vertices);
                Assert.Empty(mesh.uv);
                Assert.Empty(mesh.colors32);
                Assert.Empty(mesh.GetTriangles(0));
                Assert.True(mesh.HasVertexAttribute(VertexAttribute.TexCoord0));
                Assert.True(mesh.HasVertexAttribute(VertexAttribute.Color));

                // Rebuild at the SAME size (4): exercises cached-buffer zero-clear reuse path.
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.one });
                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(4, mesh.uv.Length);
                Assert.Equal(4, mesh.colors32.Length);
                Assert.Equal(new Color32(0, 0, 0, 0), mesh.colors32[0]);
                Assert.Equal(new Color32(0, 0, 0, 0), mesh.colors32[3]);
                Assert.Equal(Vector2.zero, mesh.uv[1]);
                Assert.Equal(Vector2.zero, mesh.uv[3]);

                // Float colors across Clear(true) -> same-size SetColors(Color[]) -> Clear(false) -> SetColors(Color32[])
                // must never alias live PackedChannel with stashed channel.
                mesh.SetColors(new[] { new Color(2f, 0.5f, 0.25f, 1f), Color.green, Color.blue, Color.white });
                mesh.Clear(true);
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.one });
                mesh.SetColors(new[] { new Color(3f, 0.25f, 0.75f, 1f), Color.red, Color.white, Color.black });
                Assert.Equal(new Color(3f, 0.25f, 0.75f, 1f), mesh.colors[0]);
                mesh.Clear(false);
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.one });
                mesh.SetColors(new[] { new Color32(11, 22, 33, 44), new Color32(55, 66, 77, 88), new Color32(99, 111, 122, 133), new Color32(144, 155, 166, 177) });
                Assert.Equal(new Color32(11, 22, 33, 44), mesh.colors32[0]);

                // Rebuild at smaller size (shrink).
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up });
                Assert.Equal(3, mesh.vertexCount);
                Assert.Equal(3, mesh.colors32.Length);

                // Grow to 5 vertices.
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.one, Vector3.forward });
                Assert.Equal(5, mesh.vertexCount);
                Assert.Equal(5, mesh.colors32.Length);

                // Clear without keeping vertex layout drops optional channels.
                mesh.Clear(false);
                Assert.False(mesh.HasVertexAttribute(VertexAttribute.TexCoord0));
                Assert.False(mesh.HasVertexAttribute(VertexAttribute.Color));
                mesh.SetVertices(new[] { Vector3.zero, Vector3.right, Vector3.up });
                Assert.Empty(mesh.uv);
                Assert.Empty(mesh.colors32);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        [Fact]
        public void InPlaceVertexReuseInvalidatesSkinnedRigidBounds()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var mesh = new Mesh();
            var rootGo = new GameObject("smr-root");
            var boneGo = new GameObject("smr-bone");
            try
            {
                boneGo.transform.SetParent(rootGo.transform, false);
                mesh.SetVertices(new[] { new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0) });
                mesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                var w = new BoneWeight { boneIndex0 = 0, weight0 = 1f };
                mesh.boneWeights = new[] { w, w, w };
                mesh.bindposes = new[] { Matrix4x4.identity };

                var smr = rootGo.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = mesh;
                smr.bones = new[] { boneGo.transform };
                smr.rootBone = boneGo.transform;
                smr.updateWhenOffscreen = true;

                var before = smr.localBounds;
                Assert.Equal(new Vector3(0.5f, 0.5f, 0f), before.center);
                var vertsBefore = mesh.m_Vertices;

                // Same-length SetVertices reuses m_Vertices in place and must still refresh RigidBounds.
                mesh.SetVertices(new[] { new Vector3(10, 0, 0), new Vector3(14, 0, 0), new Vector3(10, 4, 0) });
                Assert.Same(vertsBefore, mesh.m_Vertices);

                var after = smr.localBounds;
                Assert.Equal(new Vector3(12f, 2f, 0f), after.center);
                Assert.Equal(new Vector3(4f, 4f, 0f), after.size);
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void InPlaceVertexAndIndexReuseInvalidatesParticleMeshShapeTopologySameFrame()
        {
            var mesh = new Mesh();
            try
            {
                mesh.SetVertices(new[] { new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), new Vector3(0, 10, 0) });
                mesh.SetTriangles(new[] { 0, 1, 2 }, 0);

                var table = new ParticleSystem.MeshShapeTable();
                table.Update(mesh, Matrix4x4.identity, Vector3.one, mesh, -1, frame: 7);
                Assert.Equal(0.5f, table.TotalArea, 4);
                Assert.Equal(2, table.Triangles[2]);

                var vertsBefore = mesh.m_Vertices;
                var indicesBefore = mesh.m_SubMeshes[0].Indices;

                // Mutate triangle indices in place on the SAME unsynced frame: must rebuild Triangles and AreaEnds.
                mesh.SetTriangles(new[] { 0, 1, 3 }, 0);
                Assert.Same(indicesBefore, mesh.m_SubMeshes[0].Indices);
                table.Update(mesh, Matrix4x4.identity, Vector3.one, mesh, -1, frame: 7);
                Assert.Equal(3, table.Triangles[2]);
                Assert.Equal(5f, table.TotalArea, 4);

                // Mutate vertex positions in place on the SAME unsynced frame: must rebuild AreaEnds.
                mesh.SetVertices(new[] { new Vector3(0, 0, 0), new Vector3(2, 0, 0), new Vector3(0, 1, 0), new Vector3(0, 10, 0) });
                Assert.Same(vertsBefore, mesh.m_Vertices);
                table.Update(mesh, Matrix4x4.identity, Vector3.one, mesh, -1, frame: 7);
                Assert.Equal(10f, table.TotalArea, 4);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        [Fact]
        public void RepeatedDynamicUpdatesAllocateZeroBytes()
        {
            var mesh = new Mesh();
            mesh.MarkDynamic();
            var verts = new List<Vector3> { new(0, 0, 0), new(1, 0, 0), new(1, 1, 0), new(0, 1, 0) };
            var norms = new List<Vector3> { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
            var tans = new List<Vector4> { new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1), new(1, 0, 0, 1) };
            var cols32 = new List<Color32> { new(255, 0, 0, 255), new(0, 255, 0, 255), new(0, 0, 255, 255), new(255, 255, 255, 255) };
            var colsFloat = new List<Color> { Color.red, Color.green, Color.blue, Color.white };
            var uv0 = new List<Vector2> { Vector2.zero, Vector2.right, Vector2.one, Vector2.up };
            var uv1 = new List<Vector3> { Vector3.zero, Vector3.right, Vector3.one, Vector3.up };
            var uv2 = new List<Vector4> { Vector4.zero, Vector4.one, Vector4.zero, Vector4.one };
            var tris = new List<int> { 0, 1, 2, 0, 2, 3 };
            var indices = new List<ushort> { 0, 1, 2, 0, 2, 3 };
            var outTris = new List<int>(8);
            var outCols = new List<Color>(8);
            var outUvs = new List<Vector4>(8);
            using var nativeVerts = new NativeArray<Vector3>(verts.ToArray(), Allocator.Persistent);
            using var nativeUvs = new NativeArray<Vector2>(uv0.ToArray(), Allocator.Persistent);
            using var nativeIndices = new NativeArray<ushort>(indices.ToArray(), Allocator.Persistent);
            try
            {
                // 1. In-place dynamic updates across all channel setters.
                long inPlaceBytes = MeasureAlloc(() =>
                {
                    mesh.SetVertices(verts);
                    mesh.SetNormals(norms);
                    mesh.SetTangents(tans);
                    mesh.SetColors(cols32);
                    mesh.SetUVs(0, uv0);
                    mesh.SetUVs(1, uv1);
                    mesh.SetUVs(2, uv2);
                    mesh.SetTriangles(tris, 0);
                    mesh.SetIndices(indices, MeshTopology.Triangles, 0);
                    mesh.SetColors(colsFloat);
                    mesh.GetColors(outCols);
                    mesh.GetTriangles(outTris, 0);
                    mesh.GetUVs(2, outUvs);
                });
                Assert.Equal(0L, inPlaceBytes);

                // 2. NativeArray and range overloads allocate nothing.
                long nativeBytes = MeasureAlloc(() =>
                {
                    mesh.SetVertices(nativeVerts, 0, 4);
                    mesh.SetUVs(0, nativeUvs, 0, 4);
                    mesh.SetIndices(nativeIndices, 0, 6, MeshTopology.Triangles, 0);
                    mesh.SetVertices(verts, 0, 4);
                    mesh.SetUVs(2, uv2, 0, 4);
                    mesh.SetTriangles(tris, 0, 6, 0);
                });
                Assert.Equal(0L, nativeBytes);

                // 3. Clear(true) + full rebuild at steady vertex/index count allocates nothing.
                long clearKeepBytes = MeasureAlloc(() =>
                {
                    mesh.Clear(true);
                    mesh.SetVertices(verts);
                    mesh.SetNormals(norms);
                    mesh.SetTangents(tans);
                    mesh.SetColors(cols32);
                    mesh.SetUVs(0, uv0);
                    mesh.SetUVs(1, uv1);
                    mesh.SetUVs(2, uv2);
                    mesh.SetTriangles(tris, 0);
                });
                Assert.Equal(0L, clearKeepBytes);

                // 4. Clear(false) + full rebuild at steady vertex/index count allocates nothing.
                long clearDropBytes = MeasureAlloc(() =>
                {
                    mesh.Clear(false);
                    mesh.SetVertices(verts);
                    mesh.SetColors(colsFloat);
                    mesh.SetUVs(0, uv0);
                    mesh.SetTriangles(tris, 0);
                });
                Assert.Equal(0L, clearDropBytes);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        [Fact]
        public void StreamedPanelWriteHandlesGrowShrinkAndMultiSubmeshWithZeroAlloc()
        {
            var mesh = new Mesh();
            mesh.indexFormat = IndexFormat.UInt32;
            mesh.MarkDynamic();
            var pos = new List<Vector3>(128);
            var cols = new List<Color32>(128);
            var uvs = new List<Vector4>[8];
            for (int c = 0; c < 8; c++) uvs[c] = new List<Vector4>(128);
            var idx = new List<int>(256);
            var ranges = new (int Start, int Count)[3];

            void Fill(int quads, int batches)
            {
                pos.Clear();
                cols.Clear();
                for (int c = 0; c < 8; c++) uvs[c].Clear();
                idx.Clear();
                for (int q = 0; q < quads; q++)
                {
                    int v0 = pos.Count;
                    pos.Add(new Vector3(q, 0, 0));
                    pos.Add(new Vector3(q + 1, 0, 0));
                    pos.Add(new Vector3(q + 1, 1, 0));
                    pos.Add(new Vector3(q, 1, 0));
                    for (int k = 0; k < 4; k++)
                    {
                        cols.Add(new Color32((byte)(q + 1), 128, 64, 255));
                        for (int c = 0; c < 8; c++) uvs[c].Add(new Vector4(q, c, k, 1));
                    }
                    idx.Add(v0); idx.Add(v0 + 1); idx.Add(v0 + 2);
                    idx.Add(v0); idx.Add(v0 + 2); idx.Add(v0 + 3);
                }
                int perBatch = batches > 0 ? quads / batches : 0;
                for (int b = 0; b < batches; b++)
                {
                    int qStart = b * perBatch;
                    int qEnd = b == batches - 1 ? quads : (b + 1) * perBatch;
                    ranges[b] = (qStart * 6, (qEnd - qStart) * 6);
                }
                mesh.WriteStreamedPanel(pos, cols, uvs, idx, batches, ranges.AsSpan(0, batches));
                mesh.Sync();
            }

            try
            {
                // Warm up to peak capacity (20 quads, 3 submeshes).
                Fill(20, 3);
                Assert.Equal(80, mesh.m_StreamVertexCount);
                Assert.Equal(3, mesh.subMeshCount);
                Assert.Equal((0u, 36u, 0), mesh.UploadedIndexRange(0));
                Assert.Equal((36u, 36u, 0), mesh.UploadedIndexRange(1));
                Assert.Equal((72u, 48u, 0), mesh.UploadedIndexRange(2));

                // Fluctuate counts (shrink, empty, single batch, multi-batch) within capacity: 0 bytes allocated.
                long alloc = MeasureAlloc(() =>
                {
                    Fill(6, 2);
                    Fill(0, 0);
                    Fill(12, 1);
                    Fill(18, 3);
                }, iterations: 4);
                Assert.Equal(0L, alloc);
                Assert.Equal(72, mesh.m_StreamVertexCount);
                Assert.Equal(3, mesh.subMeshCount);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        [Fact]
        public void DynamicMeshSetVerticesSetNormalsAndRecalculateNormalsKeepDeformedOnlyAndZeroAlloc()
        {
            var mesh = new Mesh();
            try
            {
                var verts = new Vector3[]
                {
                    new(0f, 0f, 0f),
                    new(1f, 0f, 0f),
                    new(1f, 1f, 0f),
                    new(0f, 1f, 0f),
                };
                var uvs = new Vector2[]
                {
                    new(0f, 0f),
                    new(1f, 0f),
                    new(1f, 1f),
                    new(0f, 1f),
                };
                var cols = new Color32[]
                {
                    new(255, 0, 0, 255),
                    new(0, 255, 0, 255),
                    new(0, 0, 255, 255),
                    new(255, 255, 255, 255),
                };
                var tris = new int[] { 0, 1, 2, 0, 2, 3 };
                var customNormals = new Vector3[]
                {
                    Vector3.up, Vector3.up, Vector3.up, Vector3.up,
                };

                mesh.SetVertices(verts);
                mesh.SetUVs(0, uvs);
                mesh.SetColors(cols);
                mesh.SetTriangles(tris, 0);
                mesh.RecalculateNormals();

                // Initial full upload establishes m_FullUploadedVertexCount = 4.
                mesh.Sync();
                Assert.False(mesh.m_DeformedOnlyDirty);

                // Same-count vertex update preserves the UploadMeshDeformed fast path.
                verts[2] = new Vector3(1f, 1f, 0f);
                mesh.SetVertices(verts);
                Assert.True(mesh.m_DeformedOnlyDirty);

                // RecalculateNormals in the same frame preserves m_DeformedOnlyDirty and produces exact normals.
                mesh.RecalculateNormals();
                Assert.True(mesh.m_DeformedOnlyDirty);
                var computed = mesh.normals;
                Assert.Equal(4, computed.Length);
                for (int i = 0; i < 4; i++)
                {
                    Assert.InRange(computed[i].x, -1e-5f, 1e-5f);
                    Assert.InRange(computed[i].y, -1e-5f, 1e-5f);
                    Assert.InRange(computed[i].z, 1f - 1e-5f, 1f + 1e-5f);
                }

                // SetNormals in the same frame also preserves m_DeformedOnlyDirty.
                mesh.SetNormals(customNormals);
                Assert.True(mesh.m_DeformedOnlyDirty);
                Assert.Equal(Vector3.up, mesh.normals[0]);

                // Sync consumes the deformed-only dirty flag without rebuilding static channels.
                mesh.Sync();
                Assert.False(mesh.m_DeformedOnlyDirty);

                // Steady-state SetVertices + RecalculateNormals allocates zero bytes on the managed heap.
                long alloc = MeasureAlloc(() =>
                {
                    mesh.SetVertices(verts);
                    mesh.RecalculateNormals();
                }, iterations: 8);
                Assert.Equal(0L, alloc);
                Assert.True(mesh.m_DeformedOnlyDirty);

                // Negative control 1: mutating UVs invalidates deformed-only fast path, and a
                // subsequent RecalculateNormals in the same frame must NOT re-enable it.
                mesh.SetUVs(0, uvs);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.RecalculateNormals();
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();

                // Negative control 2: mutating colors invalidates deformed-only fast path.
                mesh.SetColors(cols);
                Assert.False(mesh.m_DeformedOnlyDirty);
                mesh.Sync();

                // Negative control 3: resizing vertex count invalidates deformed-only fast path.
                var grown = new Vector3[5];
                Array.Copy(verts, grown, 4);
                grown[4] = new Vector3(2f, 2f, 0f);
                mesh.SetVertices(grown);
                Assert.False(mesh.m_DeformedOnlyDirty);
            }
            finally { Object.DestroyImmediate(mesh); }
        }
    }
}
