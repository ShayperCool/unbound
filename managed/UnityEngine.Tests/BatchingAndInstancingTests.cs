using System;
using System.Collections.Generic;
using UnityEngine.Rendering;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class BatchingAndInstancingTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();
        readonly bool m_PrevSrpBatcher;

        public BatchingAndInstancingTests()
        {
            m_PrevSrpBatcher = GraphicsSettings.useScriptableRenderPipelineBatching;
            StaticBatchingUtility.ResetDomainState();
        }

        T Track<T>(T obj) where T : Object
        {
            if (obj != null) m_Owned.Add(obj);
            return obj;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i]);
            m_Owned.Clear();
            LightmapSettings.Reset();
            StaticBatchingUtility.ResetDomainState();
            GraphicsSettings.useScriptableRenderPipelineBatching = m_PrevSrpBatcher;
            GfxStream.Flush();
        }

        Mesh MakeQuadMesh(bool withNormalsAndTangents = true, bool readable = true)
        {
            var mesh = Track(new Mesh
            {
                name = "TestQuad",
                vertices = new[]
                {
                    new Vector3(-0.5f, -0.5f, 0f),
                    new Vector3(0.5f, -0.5f, 0f),
                    new Vector3(0.5f, 0.5f, 0f),
                    new Vector3(-0.5f, 0.5f, 0f),
                },
                uv = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(1f, 1f),
                    new Vector2(0f, 1f),
                },
                uv2 = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(1f, 1f),
                    new Vector2(0f, 1f),
                },
                triangles = new[] { 0, 1, 2, 0, 2, 3 },
            });
            if (withNormalsAndTangents)
            {
                mesh.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                mesh.tangents = new[]
                {
                    new Vector4(1, 0, 0, 1),
                    new Vector4(1, 0, 0, 1),
                    new Vector4(1, 0, 0, 1),
                    new Vector4(1, 0, 0, 1),
                };
            }
            mesh.RecalculateBounds();
            if (!readable) mesh.UploadMeshData(markNoLongerReadable: true);
            return mesh;
        }

        Material MakeInstancedForwardMaterial(out Shader shader, int queue = 2000, bool enableInstancing = true)
        {
            shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/BatchInstForward\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } HLSLPROGRAM\n#pragma vertex v\n#pragma fragment f\n#pragma multi_compile_instancing\nENDHLSL } } }"));
            return Track(new Material(shader) { renderQueue = queue, enableInstancing = enableInstancing });
        }

        IDisposable MockForwardPassInfo()
        {
            var prev = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.ResetForTests();
            ShaderPassInfo.s_CallForTests = name => System.Text.Json.JsonSerializer.Serialize(new
            {
                shader = name,
                found = true,
                tags = name == "Tests/DisableBatch"
                    ? new Dictionary<string, string> { ["DisableBatching"] = "True" }
                    : new Dictionary<string, string>(),
                dependencies = new Dictionary<string, string>(),
                passes = new[]
                {
                    new { name = "ForwardLit", tags = new Dictionary<string, string> { ["LightMode"] = "UniversalForward" } },
                    new { name = "MotionVectors", tags = new Dictionary<string, string> { ["LightMode"] = "MotionVectors" } },
                },
            });
            return new CallbackDispose(() =>
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prev;
            });
        }

        sealed class CallbackDispose : IDisposable
        {
            readonly Action m_Action;
            internal CallbackDispose(Action action) => m_Action = action;
            public void Dispose() => m_Action();
        }

        /// <summary>Counts `InstancedBatch` (op 45), `DrawIndexRange` (op 46), `SrpBatching` (op 47),
        /// and `Draw` (op 3) commands plus reuse-properties draws in a recorded stream.</summary>
        struct StreamSummary
        {
            internal int Draws;
            internal int ReusePropertyDraws;
            internal int DefinePropSetDraws;
            internal int ReusePropSetDraws;
            internal int InstancedBatches;
            internal int TotalInstancedCount;
            internal byte LastInstancedFlags;
            internal int DrawIndexRanges;
            internal uint LastIndexRangeStart;
            internal uint LastIndexRangeCount;
            internal int SrpBatchingOps;
            internal bool LastSrpBatchingValue;
            internal List<float> DrawModelTx;
            internal List<int> DrawSubmeshes;
        }

        static StreamSummary ScanStream(ReadOnlySpan<byte> buf)
        {
            var s = new StreamSummary { DrawModelTx = new List<float>(), DrawSubmeshes = new List<int>() };
            int pos = 0;
            while (pos < buf.Length)
            {
                byte op = buf[pos++];
                switch (op)
                {
                    case 6: // CameraOp: view(64) + proj(64) + flags(4) + optional clipPlanes(8)
                    {
                        uint flags = BitConverter.ToUInt32(buf.Slice(pos + 128, 4));
                        pos += 132 + ((flags & 512) != 0 ? 8 : 0);
                        break;
                    }
                    case 8: // KeywordOp: strId(4) + bool(1)
                        pos += 5;
                        break;
                    case 9: // DrawOp
                    {
                        s.Draws++;
                        int submesh = BitConverter.ToInt32(buf.Slice(pos + 8, 4));
                        s.DrawSubmeshes.Add(submesh);
                        // mesh(8) + submesh(4) + material(8) + pass(4) = 24, model(64) -> tx at offset 24 + 48
                        float tx = BitConverter.ToSingle(buf.Slice(pos + 24 + 48, 4));
                        s.DrawModelTx.Add(tx);
                        pos += 24 + 64 + 16 + 8; // mesh..mainTex
                        byte flags = buf[pos++];
                        pos += 16; // clip rect is always written (Rect(clip ?? default))
                        if ((flags & 32) != 0)
                        {
                            s.ReusePropertyDraws++;
                        }
                        else if ((flags & 128) != 0)
                        {
                            s.ReusePropSetDraws++;
                            pos += 4; // propSetId
                        }
                        else
                        {
                            if ((flags & 64) != 0) s.DefinePropSetDraws++;
                            uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                            pos += 4;
                            for (uint i = 0; i < n; i++) pos = SkipProperty(buf, pos);
                        }
                        break;
                    }
                    case 16: // PassTagsOp: count(4) + count * strId(4)
                    {
                        uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        pos += 4 + (int)(n * 4);
                        break;
                    }
                    case 22: // DrawSetupOp: instances(4)+args(8)+offset(4)+indexed(1)
                        pos += 17;
                        break;
                    case 30: // MeshInstanceOp: index(4)+count(4)
                        pos += 8;
                        break;
                    case 41: // DefaultRenderingLayerOp: mask(4)
                        pos += 4;
                        break;
                    case 44: // DefineStringOp: id(4) + len(4) + utf8
                    {
                        uint len = BitConverter.ToUInt32(buf.Slice(pos + 4, 4));
                        pos += 8 + (int)len;
                        break;
                    }
                    case 45: // InstancedBatchOp
                    {
                        uint count = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        byte flags = buf[pos + 4];
                        pos += 5;
                        int floats = (int)count * 16;
                        if ((flags & 1) != 0) floats += (int)count * 4;
                        if ((flags & 2) != 0) floats += (int)count * 2;
                        if ((flags & 4) != 0) floats += (int)count * 4;
                        pos += floats * 4;
                        s.InstancedBatches++;
                        s.TotalInstancedCount += (int)count;
                        s.LastInstancedFlags = flags;
                        break;
                    }
                    case 46: // DrawIndexRangeOp: first(4)+count(4)+baseV(4)
                    {
                        s.DrawIndexRanges++;
                        s.LastIndexRangeStart = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        s.LastIndexRangeCount = BitConverter.ToUInt32(buf.Slice(pos + 4, 4));
                        pos += 12;
                        break;
                    }
                    case 47: // SrpBatchingOp: enabled(1)
                    {
                        s.SrpBatchingOps++;
                        s.LastSrpBatchingValue = buf[pos] != 0;
                        pos += 1;
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unexpected opcode {op} at offset {pos - 1} (len={buf.Length})");
                }
            }
            return s;
        }

        static int SkipProperty(ReadOnlySpan<byte> buf, int pos)
        {
            pos += 4; // interned name id
            byte kind = buf[pos++];
            return kind switch
            {
                0 => pos + 4,       // FloatKind
                1 => pos + 16,      // VectorKind
                2 => pos + 8 + 16,  // TextureKind: u64 + Vec4(1,1,0,0)
                3 => pos + 4,       // IntKind
                4 => pos + 64,      // MatrixKind
                5 => pos + 8,       // BufferKind
                6 or 8 => pos + 4 + 4 + (int)BitConverter.ToUInt32(buf.Slice(pos + 4, 4)) * (int)BitConverter.ToUInt32(buf.Slice(pos, 4)) * 4,
                7 => pos + 12,      // ImageKind
                9 => pos + 4,       // ArrayRefKind
                _ => throw new InvalidOperationException($"Unexpected property kind {kind} at {pos - 1}"),
            };
        }

        [Fact]
        public void AutoInstancing_CoalescesCompatibleDraws_AndRespectsEnableInstancingAndMpbAndWinding()
        {
            using var mock = MockForwardPassInfo();
            var prevSources = FrameBuilder.Sources.ToArray();
            var cam = Track(new GameObject("Cam")).AddComponent<Camera>();
            var mesh = MakeQuadMesh();
            var mat = MakeInstancedForwardMaterial(out _, enableInstancing: true);
            // Unrelated disabled pass (MotionVectors) must not block UniversalForward coalescing.
            mat.SetShaderPassEnabled("MotionVectors", false);

            var data = new CullingData { Camera = cam };
            try
            {
                FrameBuilder.Sources.Clear();
                for (int i = 0; i < 4; i++)
                {
                    var go = Track(new GameObject("Inst" + i));
                    go.transform.position = new Vector3(i * 0.5f, 0f, 5f);
                    go.AddComponent<MeshFilter>().sharedMesh = mesh;
                    var r = go.AddComponent<MeshRenderer>();
                    r.sharedMaterial = mat;
                    data.Visible.Add(r);
                }

                var tags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var drawing = new DrawingSettings(tags[0], new SortingSettings(cam) { criteria = SortingCriteria.CommonOpaque })
                {
                    enableInstancing = true,
                };
                var filtering = new FilteringSettings(RenderQueueRange.all);

                // 4 identical-state renderers coalesce into 1 InstancedBatch + 1 Draw.
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                var summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(1, summary.InstancedBatches);
                Assert.Equal(4, summary.TotalInstancedCount);
                Assert.Equal(1, summary.Draws);

                // Control 1: material.enableInstancing = false disables auto instancing.
                mat.enableInstancing = false;
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(0, summary.InstancedBatches);
                Assert.Equal(4, summary.Draws);

                // Control 2: DrawingSettings.enableInstancing = false disables auto instancing.
                mat.enableInstancing = true;
                var noInstDrawing = drawing;
                noInstDrawing.enableInstancing = false;
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, noInstDrawing, filtering, tags);
                summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(0, summary.InstancedBatches);
                Assert.Equal(4, summary.Draws);

                // Control 3: negative-scale renderers split into separate winding batches (2 pos + 2 neg).
                data.Visible[1].transform.localScale = new Vector3(-1f, 1f, 1f);
                data.Visible[3].transform.localScale = new Vector3(-1f, 1f, 1f);
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(2, summary.InstancedBatches);
                Assert.Equal(4, summary.TotalInstancedCount);
                Assert.Equal(2, summary.Draws);

                // Control 4: MaterialPropertyBlock isolates a renderer from auto-instanced batching.
                data.Visible[1].transform.localScale = Vector3.one;
                data.Visible[3].transform.localScale = Vector3.one;
                var mpb = new MaterialPropertyBlock();
                mpb.SetColor("_BaseColor", Color.red);
                data.Visible[2].SetPropertyBlock(mpb);
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(1, summary.InstancedBatches);
                Assert.Equal(3, summary.TotalInstancedCount);
                Assert.Equal(2, summary.Draws); // 1 batch of 3 + 1 MPB draw
            }
            finally
            {
                data.Dispose();
                FrameBuilder.Sources.Clear();
                FrameBuilder.Sources.AddRange(prevSources);
            }
        }

        [Fact]
        public void TransparentSorting_PreservesStrictBackToFrontOrder()
        {
            using var mock = MockForwardPassInfo();
            var prevSources = FrameBuilder.Sources.ToArray();
            var cam = Track(new GameObject("Cam")).AddComponent<Camera>();
            var mesh = MakeQuadMesh();
            var matA = MakeInstancedForwardMaterial(out _, queue: 3000, enableInstancing: true);
            var matB = MakeInstancedForwardMaterial(out _, queue: 3000, enableInstancing: true);

            var data = new CullingData { Camera = cam };
            try
            {
                FrameBuilder.Sources.Clear();
                // Interleaved distances: matA at z=10, matB at z=7, matA at z=4 -> must draw 10, 7, 4.
                float[] zs = { 4f, 10f, 7f };
                float[] txs = { 1f, 2f, 3f };
                Material[] mats = { matA, matA, matB };
                for (int i = 0; i < 3; i++)
                {
                    var go = Track(new GameObject("T" + i));
                    go.transform.position = new Vector3(txs[i], 0f, zs[i]);
                    go.AddComponent<MeshFilter>().sharedMesh = mesh;
                    var r = go.AddComponent<MeshRenderer>();
                    r.sharedMaterial = mats[i];
                    data.Visible.Add(r);
                }
                var tags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var drawing = new DrawingSettings(tags[0], new SortingSettings(cam) { criteria = SortingCriteria.CommonTransparent })
                {
                    enableInstancing = true,
                };
                var filtering = new FilteringSettings(RenderQueueRange.transparent);

                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                var summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(0, summary.InstancedBatches);
                Assert.Equal(3, summary.Draws);
                Assert.Equal(new[] { 2f, 3f, 1f }, summary.DrawModelTx);
            }
            finally
            {
                data.Dispose();
                FrameBuilder.Sources.Clear();
                FrameBuilder.Sources.AddRange(prevSources);
            }
        }

        [Fact]
        public void StaticBatching_BakesGeometryFlipsMirroredWindingPreservesBoundsAndCoalescesIndexRanges()
        {
            using var mock = MockForwardPassInfo();
            var prevSources = FrameBuilder.Sources.ToArray();
            var cam = Track(new GameObject("Cam")).AddComponent<Camera>();
            var mesh = MakeQuadMesh(withNormalsAndTangents: true, readable: true);
            var mat = MakeInstancedForwardMaterial(out _, enableInstancing: false);
            mat.SetShaderPassEnabled("MotionVectors", false);

            var lmColor = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            LightmapSettings.lightmaps = new[] { new LightmapData { lightmapColor = lmColor } };

            var root = Track(new GameObject("BatchRoot"));
            root.transform.position = new Vector3(10f, 0f, 0f);
            var renderers = new MeshRenderer[3];
            var origBounds = new Bounds[3];
            for (int i = 0; i < 3; i++)
            {
                var go = Track(new GameObject("Child" + i));
                go.transform.SetParent(root.transform, false);
                go.transform.localPosition = new Vector3(i * 2f, 0f, 5f);
                if (i == 1) go.transform.localScale = new Vector3(-1f, 1f, 1f); // mirrored child
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;
                mr.lightmapIndex = 0;
                mr.lightmapScaleOffset = new Vector4(0.5f, 0.5f, i * 0.25f, 0.1f);
                origBounds[i] = mr.bounds;
                renderers[i] = mr;
            }

            StaticBatchingUtility.Combine(root);

            var combined = renderers[0].GetComponent<MeshFilter>().sharedMesh;
            Assert.NotNull(combined);
            Assert.Equal("Combined Mesh (root: BatchRoot)", combined.name);
            Assert.Equal(12, combined.vertexCount);
            Assert.Equal(3, combined.subMeshCount);

            for (int i = 0; i < 3; i++)
            {
                Assert.True(renderers[i].isPartOfStaticBatch);
                Assert.Same(combined, renderers[i].GetComponent<MeshFilter>().sharedMesh);
                // Per-renderer world bounds must match pre-batching bounds (not the whole combined mesh).
                Assert.Equal(origBounds[i].center.x, renderers[i].bounds.center.x, 3);
                Assert.Equal(origBounds[i].size.x, renderers[i].bounds.size.x, 3);
                // Public lightmapScaleOffset still reports the renderer's authored ST.
                Assert.Equal(i * 0.25f, renderers[i].lightmapScaleOffset.z, 4);
            }

            // Mirrored child (i == 1) flipped its triangle winding and negated tangent.w.
            int mirroredSub = renderers[1].subMeshStartIndex;
            var mirroredTris = combined.GetTriangles(mirroredSub);
            int vBase = mirroredTris[0];
            Assert.Equal(vBase + 2, mirroredTris[1]); // swapped from (0, 1, 2) -> (0, 2, 1)
            Assert.Equal(vBase + 1, mirroredTris[2]);
            Assert.Equal(-1f, combined.tangents[vBase].w, 4);

            // Baked lightmap UV1 has st applied; BakedLighting emits (1, 1, 0, 0) for unity_LightmapST.
            var uv2 = combined.uv2;
            Assert.Equal(0.25f, uv2[vBase].x, 4);
            Assert.Equal(0.1f, uv2[vBase].y, 4);
            bool owned = false;
            uint kw = 0;
            var lmProps = BakedLighting.Apply(renderers[1], null, ref owned, ref kw, lightmaps: true, probes: false, proxyVolumes: false);
            Assert.Equal(new Vector4(1f, 1f, 0f, 0f), (Vector4)lmProps[Shader.PropertyToID("unity_LightmapST")]);

            // Swapping MeshFilter.sharedMesh off the combined mesh restores authored lightmapScaleOffset.
            renderers[1].GetComponent<MeshFilter>().sharedMesh = mesh;
            owned = false;
            kw = 0;
            var swappedLmProps = BakedLighting.Apply(renderers[1], null, ref owned, ref kw, lightmaps: true, probes: false, proxyVolumes: false);
            Assert.Equal(renderers[1].lightmapScaleOffset, (Vector4)swappedLmProps[Shader.PropertyToID("unity_LightmapST")]);
            renderers[1].GetComponent<MeshFilter>().sharedMesh = combined;

            // Drawing all 3 static-batched children in a renderer list coalesces into 1 DrawIndexRange + 1 Draw.
            var data = new CullingData { Camera = cam };
            try
            {
                FrameBuilder.Sources.Clear();
                foreach (var mr in renderers) data.Visible.Add(mr);
                var tags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var drawing = new DrawingSettings(tags[0], new SortingSettings(cam) { criteria = SortingCriteria.CommonOpaque })
                {
                    perObjectData = PerObjectData.Lightmaps,
                };
                var filtering = new FilteringSettings(RenderQueueRange.all);

                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                var summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(1, summary.DrawIndexRanges);
                Assert.Equal(0u, summary.LastIndexRangeStart);
                Assert.Equal(18u, summary.LastIndexRangeCount); // 3 quads * 6 indices
                Assert.Equal(1, summary.Draws);
            }
            finally
            {
                data.Dispose();
                FrameBuilder.Sources.Clear();
                FrameBuilder.Sources.AddRange(prevSources);
            }
        }

        [Fact]
        public void StaticBatching_SkipsNonReadableMeshesAndIncompatibleChannelSingletons()
        {
            var nonReadable = MakeQuadMesh(withNormalsAndTangents: true, readable: false);
            var noTangents = MakeQuadMesh(withNormalsAndTangents: false, readable: true);
            var root = Track(new GameObject("MixedRoot"));
            var mat = MakeInstancedForwardMaterial(out _, enableInstancing: false);

            var goA = Track(new GameObject("NonReadable1"));
            goA.transform.SetParent(root.transform, false);
            goA.AddComponent<MeshFilter>().sharedMesh = nonReadable;
            var rA = goA.AddComponent<MeshRenderer>();
            rA.sharedMaterial = mat;

            var goB = Track(new GameObject("NonReadable2"));
            goB.transform.SetParent(root.transform, false);
            goB.AddComponent<MeshFilter>().sharedMesh = nonReadable;
            var rB = goB.AddComponent<MeshRenderer>();
            rB.sharedMaterial = mat;

            var goC = Track(new GameObject("SingletonNoTangents"));
            goC.transform.SetParent(root.transform, false);
            goC.AddComponent<MeshFilter>().sharedMesh = noTangents;
            var rC = goC.AddComponent<MeshRenderer>();
            rC.sharedMaterial = mat;

            StaticBatchingUtility.Combine(root);
            Assert.False(rA.isPartOfStaticBatch);
            Assert.False(rB.isPartOfStaticBatch);
            Assert.False(rC.isPartOfStaticBatch);
        }

        [Fact]
        public void SrpBatcher_EmitsSrpBatchingCommandAndReusePropertiesFlag()
        {
            GfxStream.Flush();
            GraphicsSettings.useScriptableRenderPipelineBatching = true;
            GraphicsSettings.useScriptableRenderPipelineBatching = false;
            var srpSummary = ScanStream(GfxStream.Recorded);
            Assert.Equal(2, srpSummary.SrpBatchingOps);
            Assert.False(srpSummary.LastSrpBatchingValue);

            var props = new Dictionary<int, object>
            {
                [Shader.PropertyToID("_BaseColor")] = new Vector4(0.1f, 0.2f, 0.3f, 1f),
            };
            GfxStream.Flush();
            GfxStream.Draw(1, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, props, immutableProperties: true);
            GfxStream.Draw(2, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, props, immutableProperties: true);
            GfxStream.Draw(3, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, props, immutableProperties: false);
            var drawSummary = ScanStream(GfxStream.Recorded);
            Assert.Equal(3, drawSummary.Draws);
            Assert.Equal(1, drawSummary.ReusePropertyDraws); // only the 2nd immutable draw reuses

            // Regression control: a recycled DrawPropertyPool dictionary must never trigger
            // DRAW_FLAG_REUSE_PROPERTIES across scopes after its contents are overwritten.
            GfxStream.Flush();
            Dictionary<int, object> firstRef;
            using (DrawPropertyPool.Begin())
            {
                firstRef = DrawPropertyPool.Copy(null);
                firstRef[Shader.PropertyToID("unity_LightData")] = DrawPropertyPool.Vector4Box(new Vector4(0f, 1f, 1f, 0f));
                GfxStream.Draw(1, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, firstRef, immutableProperties: true);
            }
            using (DrawPropertyPool.Begin())
            {
                var secondRef = DrawPropertyPool.Copy(null);
                Assert.Same(firstRef, secondRef);
                secondRef[Shader.PropertyToID("unity_LightData")] = DrawPropertyPool.Vector4Box(new Vector4(0f, 4f, 1f, 0f));
                GfxStream.Draw(2, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, secondRef, immutableProperties: true);
            }
            var poolSummary = ScanStream(GfxStream.Recorded);
            Assert.Equal(2, poolSummary.Draws);
            Assert.Equal(0, poolSummary.ReusePropertyDraws);
            Assert.Equal(0, poolSummary.ReusePropSetDraws);

            // Interleaved immutable property sets (e.g. multiple BatchRendererGroup batches)
            // define once and reuse across interleaved draws via DrawFlagReusePropSet, while
            // InvalidateDrawPropertyReuse safely forces re-definition with a fresh id.
            var propsA = new Dictionary<int, object>
            {
                [Shader.PropertyToID("_BaseColor")] = new Vector4(0.2f, 0.4f, 0.6f, 1f),
            };
            var propsB = new Dictionary<int, object>
            {
                [Shader.PropertyToID("_BaseColor")] = new Vector4(0.8f, 0.1f, 0.3f, 1f),
            };
            GfxStream.Flush();
            GfxStream.Draw(1, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsA, immutableProperties: true);
            GfxStream.Draw(2, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsB, immutableProperties: true);
            GfxStream.Draw(3, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsA, immutableProperties: true);
            GfxStream.Draw(4, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsA, immutableProperties: true);
            GfxStream.Draw(5, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsB, immutableProperties: true);
            GfxStream.InvalidateDrawPropertyReuse();
            GfxStream.Draw(6, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsA, immutableProperties: true);
            GfxStream.Draw(7, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsB, immutableProperties: true);
            GfxStream.Draw(8, 0, 10, 0, Matrix4x4.identity, Color.white, 0, null, propsA, immutableProperties: true);
            var interleaved = ScanStream(GfxStream.Recorded);
            Assert.Equal(8, interleaved.Draws);
            Assert.Equal(4, interleaved.DefinePropSetDraws); // A(0), B(1), post-invalidate A(2), B(3)
            Assert.Equal(3, interleaved.ReusePropSetDraws);  // draw 3(A), draw 5(B), draw 8(A)
            Assert.Equal(1, interleaved.ReusePropertyDraws); // draw 4(consecutive A)
        }

        [Fact]
        public void StaticBatching_MultiMaterialRenderersCoalescePerMaterialContiguously()
        {
            using var mock = MockForwardPassInfo();
            var prevSources = FrameBuilder.Sources.ToArray();
            var cam = Track(new GameObject("Cam")).AddComponent<Camera>();
            var matA = MakeInstancedForwardMaterial(out _, enableInstancing: false);
            var matB = MakeInstancedForwardMaterial(out _, enableInstancing: false);

            var mesh = Track(new Mesh
            {
                name = "TwoSubmesh",
                vertices = new[]
                {
                    new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0),
                    new Vector3(0, 0, 1), new Vector3(1, 0, 1), new Vector3(0, 1, 1),
                },
                normals = new[] { Vector3.up, Vector3.up, Vector3.up, Vector3.up, Vector3.up, Vector3.up },
                subMeshCount = 2,
            });
            mesh.SetTriangles(new[] { 0, 1, 2 }, 0);
            mesh.SetTriangles(new[] { 3, 4, 5 }, 1);
            mesh.RecalculateBounds();

            var root = Track(new GameObject("MultiRoot"));
            var renderers = new MeshRenderer[3];
            for (int i = 0; i < 3; i++)
            {
                var go = Track(new GameObject("Wall" + i));
                go.transform.SetParent(root.transform, false);
                go.transform.localPosition = new Vector3(i * 0.5f, 0f, 6f);
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterials = new[] { matA, matB };
                renderers[i] = mr;
            }

            StaticBatchingUtility.Combine(root);
            Assert.All(renderers, r => Assert.True(r.isPartOfStaticBatch));

            var data = new CullingData { Camera = cam };
            try
            {
                FrameBuilder.Sources.Clear();
                foreach (var mr in renderers) data.Visible.Add(mr);
                var tags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var drawing = new DrawingSettings(tags[0], new SortingSettings(cam) { criteria = SortingCriteria.CommonOpaque });
                var filtering = new FilteringSettings(RenderQueueRange.all);

                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                var summary = ScanStream(GfxStream.Recorded);
                // 3 walls x 2 materials = 6 submeshes -> 2 contiguous DrawIndexRange calls (1 per material).
                Assert.Equal(2, summary.DrawIndexRanges);
                Assert.Equal(2, summary.Draws);
            }
            finally
            {
                data.Dispose();
                FrameBuilder.Sources.Clear();
                FrameBuilder.Sources.AddRange(prevSources);
            }
        }

        [Fact]
        public void StaticBatching_Preserves4DUvs_RespectsDisableBatching_AndMapsCommandBufferDrawRendererSubmesh()
        {
            using var mock = MockForwardPassInfo();
            var shaderDisable = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/DisableBatch\" { SubShader { Tags { \"DisableBatching\"=\"True\" } Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var matDisable = Track(new Material(shaderDisable));
            var matOverrideDisable = MakeInstancedForwardMaterial(out _, enableInstancing: false);
            matOverrideDisable.SetOverrideTag("DisableBatching", "True");
            var matNormal = MakeInstancedForwardMaterial(out _, enableInstancing: false);

            var mesh4D = Track(new Mesh
            {
                name = "Mesh4DUV",
                vertices = new[] { Vector3.zero, Vector3.right, Vector3.up },
                triangles = new[] { 0, 1, 2 },
            });
            mesh4D.SetUVs(0, new List<Vector4>
            {
                new Vector4(0.1f, 0.2f, 0.3f, 0.4f),
                new Vector4(0.5f, 0.6f, 0.7f, 0.8f),
                new Vector4(0.9f, 1.0f, 1.1f, 1.2f),
            });
            mesh4D.RecalculateBounds();

            var root = Track(new GameObject("Root4D"));
            var rs = new MeshRenderer[3];
            for (int i = 0; i < 3; i++)
            {
                var go = Track(new GameObject("Q" + i));
                go.transform.SetParent(root.transform, false);
                go.transform.localPosition = new Vector3(i * 2f, 0f, 0f);
                go.AddComponent<MeshFilter>().sharedMesh = mesh4D;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = matNormal;
                rs[i] = mr;
            }
            // Add two renderers with DisableBatching=True — neither must be statically batched.
            var dis0 = Track(new GameObject("Dis0"));
            dis0.transform.SetParent(root.transform, false);
            dis0.AddComponent<MeshFilter>().sharedMesh = mesh4D;
            var disMr0 = dis0.AddComponent<MeshRenderer>();
            disMr0.sharedMaterial = matDisable;
            var dis1 = Track(new GameObject("Dis1"));
            dis1.transform.SetParent(root.transform, false);
            dis1.AddComponent<MeshFilter>().sharedMesh = mesh4D;
            var disMr1 = dis1.AddComponent<MeshRenderer>();
            disMr1.sharedMaterial = matOverrideDisable;

            StaticBatchingUtility.Combine(root);
            Assert.False(disMr0.isPartOfStaticBatch);
            Assert.False(disMr1.isPartOfStaticBatch);
            Assert.All(rs, r => Assert.True(r.isPartOfStaticBatch));

            // 4D UV channel dimension and z/w components must survive combining.
            var combined = rs[0].GetComponent<MeshFilter>().sharedMesh;
            Assert.Equal(4, combined.GetVertexAttributeDimension(VertexAttribute.TexCoord0));
            var outUvs = new List<Vector4>();
            combined.GetUVs(0, outUvs);
            Assert.Equal(9, outUvs.Count);
            Assert.Equal(new Vector4(0.1f, 0.2f, 0.3f, 0.4f), outUvs[0]);
            Assert.Equal(new Vector4(0.9f, 1.0f, 1.1f, 1.2f), outUvs[8]);

            // CommandBuffer.DrawRenderer on the 2nd and 3rd static-batched children must emit
            // each renderer's mapped submesh index in the combined mesh, not 0.
            using var cmd = new CommandBuffer();
            cmd.DrawRenderer(rs[0], matNormal, 0, 0);
            cmd.DrawRenderer(rs[1], matNormal, 0, 0);
            cmd.DrawRenderer(rs[2], matNormal, 0, 0);
            GfxStream.Flush();
            Graphics.ExecuteCommandBuffer(cmd);
            var summary = ScanStream(GfxStream.Recorded);
            Assert.Equal(3, summary.Draws);
            Assert.Equal(new[] { rs[0].subMeshStartIndex, rs[1].subMeshStartIndex, rs[2].subMeshStartIndex }, summary.DrawSubmeshes);
            Assert.Equal(3, new HashSet<int>(summary.DrawSubmeshes).Count);
        }

        [Fact]
        public void ReuseProperties_DoesNotAliasInPlaceMutatedPropertyBlockAcrossOverrideDraws()
        {
            using var mock = MockForwardPassInfo();
            var prevSources = FrameBuilder.Sources.ToArray();
            var cam = Track(new GameObject("Cam")).AddComponent<Camera>();
            var mesh = MakeQuadMesh();
            var mat = MakeInstancedForwardMaterial(out _, enableInstancing: false);
            var overrideMat = MakeInstancedForwardMaterial(out _, enableInstancing: false);

            var go = Track(new GameObject("MpbObj"));
            go.transform.position = new Vector3(0f, 0f, 5f);
            go.AddComponent<MeshFilter>().sharedMesh = mesh;
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterial = mat;

            var mpb = new MaterialPropertyBlock();
            mpb.SetVector("_BaseColor", new Vector4(1f, 0f, 0f, 1f));
            mr.SetPropertyBlock(mpb);

            var data = new CullingData { Camera = cam };
            try
            {
                FrameBuilder.Sources.Clear();
                data.Visible.Add(mr);
                var tags = new List<ShaderTagId> { new ShaderTagId("UniversalForward") };
                var drawing = new DrawingSettings(tags[0], new SortingSettings(cam) { criteria = SortingCriteria.CommonOpaque })
                {
                    overrideMaterial = overrideMat,
                    overrideMaterialPassIndex = 0,
                };
                var filtering = new FilteringSettings(RenderQueueRange.all);

                // Two consecutive DrawRendererList calls with overrideMaterial (no PassTags emitted)
                // and an in-place SetPropertyBlock mutation between them without flushing GfxStream.
                GfxStream.Flush();
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);
                mpb.SetVector("_BaseColor", new Vector4(0f, 1f, 0f, 1f));
                mr.SetPropertyBlock(mpb);
                FrameBuilder.DrawRendererList(data, drawing, filtering, tags);

                var summary = ScanStream(GfxStream.Recorded);
                Assert.Equal(2, summary.Draws);
                Assert.Equal(0, summary.ReusePropertyDraws);
            }
            finally
            {
                data.Dispose();
                FrameBuilder.Sources.Clear();
                FrameBuilder.Sources.AddRange(prevSources);
            }
        }

        [Fact]
        public unsafe void TryDotsIndirectDrawFast_MatchesStandardFourCallStreamBytes()
        {
            var header = new Unbound.Runtime.BatchCulling.Header
            {
                RenderingLayer = 1u,
                Flags = 3u,
                Center = new Vector3(1f, 2f, 3f),
                Extent = new Vector3(4f, 5f, 6f),
            };
            var propsA = new Dictionary<int, object> { [Shader.PropertyToID("_BaseColor")] = new Vector4(1f, 0.5f, 0.25f, 1f) };
            var propsB = new Dictionary<int, object> { [Shader.PropertyToID("_BaseColor")] = new Vector4(0.25f, 0.5f, 1f, 1f) };
            var model = Matrix4x4.identity;
            var color = Color.white;

            // Record reference stream using the 4-call path: define A, reuse A (consecutive), define B, reuse A (interleaved).
            GfxStream.Flush();
            GfxStream.Draw(11UL, 0, 21UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
            GfxStream.DotsDraw(header, 16u, 64u, 7u, null, 0);
            GfxStream.DrawShape(MeshTopology.Triangles, 0);
            GfxStream.DrawSetup(new Unbound.Runtime.DrawSetup { Instances = 1, Args = 99UL, Offset = 40u, Indexed = true });
            GfxStream.Draw(12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
            GfxStream.Draw(13UL, 0, 23UL, GfxStream.TaggedPasses, model, color, 0, null, propsB, immutableProperties: true);
            GfxStream.DotsDraw(header, 32u, 128u, 9u, null, 0);
            GfxStream.DrawShape(null, 0);
            GfxStream.DrawSetup(new Unbound.Runtime.DrawSetup { Instances = 1, Args = 99UL, Offset = 80u, Indexed = true });
            GfxStream.Draw(14UL, 2, 24UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
            byte[] expected = GfxStream.Recorded.ToArray();

            // Record fast-path stream for the same sequence.
            GfxStream.Flush();
            // Control: unseen properties return false.
            Assert.False(GfxStream.TryDotsIndirectDrawFast(header, 16u, 64u, 7u, MeshTopology.Triangles, 99UL, 40u, 12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, propsA));
            GfxStream.Draw(11UL, 0, 21UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
            Assert.True(GfxStream.TryDotsIndirectDrawFast(header, 16u, 64u, 7u, MeshTopology.Triangles, 99UL, 40u, 12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, propsA));
            GfxStream.Draw(13UL, 0, 23UL, GfxStream.TaggedPasses, model, color, 0, null, propsB, immutableProperties: true);
            Assert.True(GfxStream.TryDotsIndirectDrawFast(header, 32u, 128u, 9u, null, 99UL, 80u, 14UL, 2, 24UL, GfxStream.TaggedPasses, model, color, propsA));
            byte[] actual = GfxStream.Recorded.ToArray();

            Assert.Equal(expected, actual);

            // Active scissor rect is encoded byte-identically by the fast path too.
            var scissor = new Rect(0, 0, 10, 10);
            try
            {
                GfxStream.Flush();
                GfxStream.Scissor(scissor);
                GfxStream.Draw(11UL, 0, 21UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
                GfxStream.DotsDraw(header, 16u, 64u, 7u, null, 0);
                GfxStream.DrawShape(MeshTopology.Triangles, 0);
                GfxStream.DrawSetup(new Unbound.Runtime.DrawSetup { Instances = 1, Args = 99UL, Offset = 40u, Indexed = true });
                GfxStream.Draw(12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
                byte[] expectedScissor = GfxStream.Recorded.ToArray();

                GfxStream.Flush();
                GfxStream.Scissor(scissor);
                GfxStream.Draw(11UL, 0, 21UL, GfxStream.TaggedPasses, model, color, 0, null, propsA, immutableProperties: true);
                Assert.True(GfxStream.TryDotsIndirectDrawFast(header, 16u, 64u, 7u, MeshTopology.Triangles, 99UL, 40u, 12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, propsA));
                byte[] actualScissor = GfxStream.Recorded.ToArray();

                Assert.Equal(expectedScissor, actualScissor);
            }
            finally
            {
                GfxStream.Scissor(null);
                GfxStream.Flush();
            }

            // Control: flushing/resetting the stream clears property-set reuse state before matching.
            Assert.False(GfxStream.TryDotsIndirectDrawFast(header, 16u, 64u, 7u, MeshTopology.Triangles, 99UL, 40u, 12UL, 1, 22UL, GfxStream.TaggedPasses, model, color, propsA));
        }

        [Fact]
        public void StaticBatching_CombineSceneStaticRunsInStandalonePlayerAndRespectsEditModeGuard()
        {
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevPlaying = EditorSession.IsPlaying;
            try
            {
                var mesh = MakeQuadMesh(withNormalsAndTangents: false, readable: true);
                var mat = MakeInstancedForwardMaterial(out _, enableInstancing: false);

                GameObject MakeStaticGo(string name, float x)
                {
                    var go = Track(new GameObject(name));
                    go.m_StaticEditorFlags = 4u; // BatchingStatic
                    go.transform.position = new Vector3(x, 0f, 5f);
                    go.AddComponent<MeshFilter>().sharedMesh = mesh;
                    go.AddComponent<MeshRenderer>().sharedMaterial = mat;
                    return go;
                }

                var a = MakeStaticGo("StaticA", 0f);
                var b = MakeStaticGo("StaticB", 3f);

                // Control: Edit mode (not playing, not standalone) must NEVER combine.
                ProjectInfo.IsDesktopPlayer = false;
                EditorSession.IsPlaying = false;
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.False(a.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(b.GetComponent<MeshRenderer>().isPartOfStaticBatch);

                // Standalone player (IsDesktopPlayer = true, EditorSession.IsPlaying = false) MUST combine.
                ProjectInfo.IsDesktopPlayer = true;
                EditorSession.IsPlaying = false;
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.True(a.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(b.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.Same(
                    a.GetComponent<MeshFilter>().sharedMesh,
                    b.GetComponent<MeshFilter>().sharedMesh);
            }
            finally
            {
                StaticBatchingUtility.ResetDomainState();
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                EditorSession.IsPlaying = prevPlaying;
            }
        }

        [Fact]
        public void StaticBatching_StandaloneReadsPackedUdocProjectSettingsAndHonorsDisabledFlag()
        {
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevPlaying = EditorSession.IsPlaying;
            string prevProjectPath = ProjectInfo.ProjectPath;
            var prevLoader = Native.DocumentLoaderOverride;
            string tempDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"unbound_sb_udoc_{Guid.NewGuid():N}");
            try
            {
                // Stage a packed standalone layout containing ONLY ProjectSettings.asset.udoc (no loose .asset),
                // matching `unbound build desktop`.
                string psDir = System.IO.Path.Combine(tempDir, "ProjectSettings");
                System.IO.Directory.CreateDirectory(psDir);
                System.IO.File.WriteAllBytes(System.IO.Path.Combine(psDir, "ProjectSettings.asset.udoc"), new byte[] { 1 });

                int configuredStaticBatching = 0;
                Native.DocumentLoaderOverride = key =>
                {
                    if (!key.EndsWith("ProjectSettings.asset", StringComparison.OrdinalIgnoreCase))
                        return null;
                    using var jdoc = System.Text.Json.JsonDocument.Parse(
                        $"{{\"m_BuildTargetBatching\":[{{\"m_BuildTarget\":\"Standalone\",\"m_StaticBatching\":{configuredStaticBatching},\"m_DynamicBatching\":0}}]}}");
                    var root = YNode.FromJson(jdoc.RootElement);
                    return new List<YDocument> { new YDocument { ClassId = 129, FileId = 1, Body = root } };
                };

                var mesh = MakeQuadMesh(withNormalsAndTangents: false, readable: true);
                var mat = MakeInstancedForwardMaterial(out _, enableInstancing: false);

                GameObject MakeStaticGo(string name, float x, bool withAnimator)
                {
                    var go = Track(new GameObject(name));
                    go.m_StaticEditorFlags = 20u; // BatchingStatic | OccludeeStatic
                    go.transform.position = new Vector3(x, 2f, 5f);
                    go.AddComponent<MeshFilter>().sharedMesh = mesh;
                    go.AddComponent<MeshRenderer>().sharedMaterial = mat;
                    if (withAnimator)
                        go.AddComponent<Animator>();
                    return go;
                }

                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.IsDesktopPlayer = true;
                EditorSession.IsPlaying = false;

                // 1) m_StaticBatching = 0 in packed ProjectSettings.asset.udoc MUST skip scene static batching.
                var animatedOff = MakeStaticGo("AnimatedBladesOff", 10f, withAnimator: true);
                var staticOff = MakeStaticGo("StaticHouseOff", 14f, withAnimator: false);
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.False(animatedOff.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.False(staticOff.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.Same(mesh, animatedOff.GetComponent<MeshFilter>().sharedMesh);

                // 2) Control: m_StaticBatching = 1 in packed ProjectSettings.asset.udoc MUST combine.
                configuredStaticBatching = 1;
                var animatedOn = MakeStaticGo("AnimatedBladesOn", 20f, withAnimator: true);
                var staticOn = MakeStaticGo("StaticHouseOn", 24f, withAnimator: false);
                StaticBatchingUtility.ResetDomainState();
                StaticBatchingUtility.CombineSceneStaticIfNeeded();
                Assert.True(animatedOn.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.True(staticOn.GetComponent<MeshRenderer>().isPartOfStaticBatch);
                Assert.Same(
                    animatedOn.GetComponent<MeshFilter>().sharedMesh,
                    staticOn.GetComponent<MeshFilter>().sharedMesh);
            }
            finally
            {
                StaticBatchingUtility.ResetDomainState();
                Native.DocumentLoaderOverride = prevLoader;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                EditorSession.IsPlaying = prevPlaying;
                try { if (System.IO.Directory.Exists(tempDir)) System.IO.Directory.Delete(tempDir, true); } catch { }
            }
        }
    }
}
