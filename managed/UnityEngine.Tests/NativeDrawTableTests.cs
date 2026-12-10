using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text.Json;
using UnityEngine.Rendering;
using Unbound.Runtime;
using Unbound.Runtime.Profiling;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests and controls for the native multi-table 3D DrawTable pipeline
    /// (FFI layout parity, material/mesh/MPB/transform invalidation, renderingLayerMask,
    /// ShadowCastingMode toggles, overrideMaterial bypass, and MotionVectors pre-filtering).</summary>
    [Collection("Frames")]
    public class NativeDrawTableTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();
        readonly bool m_PrevSrpBatcher;
        readonly RenderPipelineAsset m_PrevPipelineAsset;
        readonly FrameBuilder.IDrawSource[] m_PrevSources;

        public NativeDrawTableTests()
        {
            m_PrevSrpBatcher = GraphicsSettings.useScriptableRenderPipelineBatching;
            m_PrevPipelineAsset = GraphicsSettings.defaultRenderPipeline;
            m_PrevSources = FrameBuilder.Sources.ToArray();
            FrameBuilder.Sources.Clear();
            StaticBatchingUtility.ResetDomainState();
            FrameBuilder.ClearShadowSlotCache();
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
            FrameBuilder.Sources.Clear();
            FrameBuilder.Sources.AddRange(m_PrevSources);
            StaticBatchingUtility.ResetDomainState();
            FrameBuilder.ClearShadowSlotCache();
            GraphicsSettings.useScriptableRenderPipelineBatching = m_PrevSrpBatcher;
            GraphicsSettings.defaultRenderPipeline = m_PrevPipelineAsset;
            GfxStream.Flush();
        }

        sealed class DummyPipeline : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

        sealed class DummyPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => new DummyPipeline();
        }

        sealed class CallbackDispose : IDisposable
        {
            readonly Action m_Action;
            internal CallbackDispose(Action action) => m_Action = action;
            public void Dispose() => m_Action();
        }

        IDisposable MockStandardPasses()
        {
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var prevDeclCall = ShaderDeclarations.s_CallForTests;
            var prevDeclFrame = ShaderDeclarations.s_FrameForTests;
            ShaderPassInfo.ResetForTests();
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;

            ShaderPassInfo.s_CallForTests = name => JsonSerializer.Serialize(new
            {
                shader = name,
                found = true,
                tags = new Dictionary<string, string>(),
                dependencies = new Dictionary<string, string>(),
                passes = new[]
                {
                    new { name = "UniversalForward", tags = new Dictionary<string, string> { ["LightMode"] = "UniversalForward" } },
                    new { name = "ShadowCaster", tags = new Dictionary<string, string> { ["LightMode"] = "ShadowCaster" } },
                    new { name = "MotionVectors", tags = new Dictionary<string, string> { ["LightMode"] = "MotionVectors" } },
                },
            });

            ShaderDeclarations.s_CallForTests = (method, name) => JsonSerializer.Serialize(new
            {
                found = true,
                subshaders_known = true,
                subshaders = new[]
                {
                    new
                    {
                        tags = Array.Empty<string[]>(),
                        lod = 100,
                        runs = true,
                        passes = new object[]
                        {
                            new
                            {
                                name = "UniversalForward",
                                tags = new[] { new[] { "LightMode", "UniversalForward" } },
                                instancing = true,
                                keyword_sets = Array.Empty<string[]>(),
                            },
                            new
                            {
                                name = "ShadowCaster",
                                tags = new[] { new[] { "LightMode", "ShadowCaster" } },
                                instancing = true,
                                keyword_sets = Array.Empty<string[]>(),
                            },
                            new
                            {
                                name = "MotionVectors",
                                tags = new[] { new[] { "LightMode", "MotionVectors" } },
                                instancing = false,
                                keyword_sets = Array.Empty<string[]>(),
                            },
                        },
                    },
                },
            });

            return new CallbackDispose(() =>
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                ShaderDeclarations.s_CallForTests = prevDeclCall;
                ShaderDeclarations.s_FrameForTests = prevDeclFrame;
                ShaderDeclarations.ResetForTests();
            });
        }

        Mesh MakeQuadMesh(string name = "DrawTableQuad")
        {
            var mesh = Track(new Mesh
            {
                name = name,
                vertices = new[]
                {
                    new Vector3(-0.5f, -0.5f, 0f),
                    new Vector3(0.5f, -0.5f, 0f),
                    new Vector3(0.5f, 0.5f, 0f),
                    new Vector3(-0.5f, 0.5f, 0f),
                },
                triangles = new[] { 0, 1, 2, 0, 2, 3 },
            });
            mesh.RecalculateBounds();
            return mesh;
        }

        Camera MakeCamera()
        {
            var go = Track(new GameObject("DrawTableCam"));
            go.transform.position = new Vector3(0f, 0f, -30f);
            go.transform.rotation = Quaternion.identity;
            var cam = go.AddComponent<Camera>();
            cam.nearClipPlane = 0.1f;
            cam.farClipPlane = 100f;
            return cam;
        }

        MeshRenderer MakeMeshRenderer(string name, Vector3 pos, Mesh mesh, params Material[] materials)
        {
            var go = Track(new GameObject(name));
            go.transform.position = pos;
            var mf = go.AddComponent<MeshFilter>();
            mf.sharedMesh = mesh;
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterials = materials;
            return mr;
        }

        [Fact]
        public void DrawTableFfiStructLayoutsMatchNativeAbi()
        {
            Assert.Equal(168, Marshal.SizeOf<NativeDrawEntry>());
            Assert.Equal(32, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.StateMat)));
            Assert.Equal(40, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.QueueKey)));
            Assert.Equal(44, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.ShaderIdKey)));
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.SubmeshOrIndexStart)));
            Assert.Equal(80, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.Triangles)));
            Assert.Equal(104, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.Model)));

            Assert.Equal(64, Marshal.SizeOf<NativeSortKey>());
            Assert.Equal(8, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.QueueDist)));
            Assert.Equal(40, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.ShaderId)));
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.Index)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.Sequence)));

            Assert.Equal(40, Marshal.SizeOf<NativeShadowEmitParams>());
            Assert.Equal(20, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.DefaultRenderingLayerMask)));
            Assert.Equal(24, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.RenderingLayerStrId)));
            Assert.Equal(32, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.SequenceStart)));

            Assert.Equal(72, Marshal.SizeOf<NativeVisibleEmitParams>());
            Assert.Equal(27, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.AxisMode)));
            Assert.Equal(32, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CamPos)));
            Assert.Equal(44, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CamAxis)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.DefaultRenderingLayerMask)));
            Assert.Equal(64, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.SequenceStart)));

            Assert.Equal(88, Marshal.SizeOf<NativeEmitSegment>());
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeEmitSegment>(nameof(NativeEmitSegment.FirstMaterial)));
            Assert.Equal(64, (int)Marshal.OffsetOf<NativeEmitSegment>(nameof(NativeEmitSegment.FirstSrpKey)));

            Assert.Equal(128, Marshal.SizeOf<NativeShadowEmitResult>());
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeShadowEmitResult>(nameof(NativeShadowEmitResult.NextSequence)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeShadowEmitResult>(nameof(NativeShadowEmitResult.StreamBytesPtr)));
        }

        [Fact]
        public void VisiblePassHandlesMaterialEditsMpbShadowToggleRlmAndTransformMirror()
        {
            Assert.True(RenderWorldNative.HasDrawTable, "libunbound_world DrawTable API should be loaded");
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;
            GraphicsSettings.useScriptableRenderPipelineBatching = true;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh();
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestDrawTableVisible\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var matA = Track(new Material(shader) { name = "MatA", renderQueue = 2000, enableInstancing = true });
            var matB = Track(new Material(shader) { name = "MatB", renderQueue = 2000, enableInstancing = true });
            var unrelatedMat = Track(new Material(shader) { name = "Unrelated", renderQueue = 2000 });

            var r1 = MakeMeshRenderer("R1", new Vector3(-2f, 0f, 0f), mesh, matA);
            var r2 = MakeMeshRenderer("R2", new Vector3(0f, 0f, 0f), mesh, matA);
            var r3 = MakeMeshRenderer("R3", new Vector3(2f, 0f, 0f), mesh, matB);

            long DrawVisiblePass(bool useOverride = false)
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                {
                    criteria = SortingCriteria.CommonOpaque,
                })
                {
                    enableInstancing = true,
                    perObjectData = PerObjectData.None,
                    overrideMaterial = useOverride ? matB : null,
                };
                var filtering = new FilteringSettings(RenderQueueRange.opaque);
                var rlp = new RendererListParams(culling, drawing, filtering);
                var rl = ctx.CreateRendererList(ref rlp);
                var cb = new CommandBuffer();
                cb.DrawRendererList(rl);
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                RenderStats.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();
                return RenderStats.LastDraws;
            }

            // Frame 1 (populate) + Frame 2 (cached hit after unrelated material edit).
            // r1 & r2 share matA (coalesced or 2 draws); r3 uses matB.
            long draws1 = DrawVisiblePass();
            Assert.Equal(2, draws1);
            unrelatedMat.SetFloat("_Dummy", 42f);
            long draws2 = DrawVisiblePass();
            Assert.Equal(draws1, draws2);

            // Toggle ShadowsOnly on r3: must be excluded from visible pass immediately (1 instanced draw for r1+r2).
            r3.shadowCastingMode = ShadowCastingMode.ShadowsOnly;
            long drawsShadowsOnly = DrawVisiblePass();
            Assert.Equal(1, drawsShadowsOnly);
            r3.shadowCastingMode = ShadowCastingMode.On;

            // Custom renderingLayerMask + mirrored negative scale + MaterialPropertyBlock breaks batching cleanly.
            r1.renderingLayerMask = 4u;
            r2.transform.localScale = new Vector3(-1f, 1f, 1f);
            var mpb = new MaterialPropertyBlock();
            mpb.SetFloat("_Tint", 0.5f);
            r1.SetPropertyBlock(mpb);
            long drawsCustom = DrawVisiblePass();
            Assert.Equal(3, drawsCustom);

            // Clearing MPB, restoring RLM & scale, and mutating mesh restores coalescing.
            r1.SetPropertyBlock(null);
            r1.renderingLayerMask = 1u;
            r2.transform.localScale = Vector3.one;
            mesh.MarkDynamic();
            long drawsAfterReset = DrawVisiblePass();
            Assert.Equal(2, drawsAfterReset);

            // Control: overrideMaterial bypasses DrawTable cleanly and merges all 3 onto matB.
            long drawsOverride = DrawVisiblePass(useOverride: true);
            Assert.Equal(1, drawsOverride);
        }

        [Fact]
        public void MotionVectorsPreFilterKeepsObjectMotionAndRespectsForceAllControl()
        {
            Assert.True(RenderWorldNative.HasDrawTable, "libunbound_world DrawTable API should be loaded");
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("MotionQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestMotionPreFilter\" { SubShader { Pass { Tags { \"LightMode\"=\"MotionVectors\" } } } }"));
            var mat = Track(new Material(shader) { name = "MotionMat", renderQueue = 2000 });

            var staticCamMotion = MakeMeshRenderer("StaticCamMotion", new Vector3(-2f, 0f, 0f), mesh, mat);
            staticCamMotion.motionVectorGenerationMode = MotionVectorGenerationMode.Camera;

            var objectMotion = MakeMeshRenderer("ObjectMotion", new Vector3(0f, 0f, 0f), mesh, mat);
            objectMotion.motionVectorGenerationMode = MotionVectorGenerationMode.Object;

            var forceNoMotion = MakeMeshRenderer("ForceNoMotion", new Vector3(2f, 0f, 0f), mesh, mat);
            forceNoMotion.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion;

            long DrawMotionPass(bool forceAll)
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("MotionVectors"), new SortingSettings(cam)
                {
                    criteria = SortingCriteria.CommonOpaque,
                })
                {
                    perObjectData = PerObjectData.MotionVectors,
                };
                var filtering = new FilteringSettings(RenderQueueRange.opaque)
                {
                    forceAllMotionVectorObjects = forceAll,
                };
                var rlp = new RendererListParams(culling, drawing, filtering);
                var rl = ctx.CreateRendererList(ref rlp);
                var cb = new CommandBuffer();
                cb.DrawRendererList(rl);
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                RenderStats.EndFrame();
                return RenderStats.LastDraws;
            }

            // Default MotionVectors pass keeps Object + ForceNoMotion (2 draws), skipping Camera-only static renderer.
            long filteredDraws = DrawMotionPass(forceAll: false);
            Assert.Equal(2, filteredDraws);

            // Control: forceAllMotionVectorObjects = true draws all 3 renderers including Camera-mode renderer.
            long allDraws = DrawMotionPass(forceAll: true);
            Assert.Equal(3, allDraws);
        }

        static List<(ulong Material, Matrix4x4 Model)> ReadDrawOps(ReadOnlySpan<byte> buf)
        {
            var draws = new List<(ulong, Matrix4x4)>();
            int pos = 0;
            while (pos < buf.Length)
            {
                byte op = buf[pos++];
                switch (op)
                {
                    case 6: // CameraOp
                    {
                        uint flags = BitConverter.ToUInt32(buf.Slice(pos + 128, 4));
                        pos += 132 + ((flags & 512) != 0 ? 8 : 0);
                        break;
                    }
                    case 8: pos += 5; break; // KeywordOp
                    case 9: // DrawOp
                    {
                        ulong mat = BitConverter.ToUInt64(buf.Slice(pos + 8, 8));
                        var m = new Matrix4x4();
                        int mPos = pos + 24;
                        for (int i = 0; i < 16; i++)
                            m[i] = BitConverter.ToSingle(buf.Slice(mPos + i * 4, 4));
                        draws.Add((mat, m));
                        pos += 24 + 64 + 16 + 8;
                        byte flags = buf[pos++];
                        pos += 16;
                        if ((flags & 32) == 0)
                        {
                            uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                            pos += 4;
                            for (uint i = 0; i < n; i++) pos = SkipDrawProperty(buf, pos);
                        }
                        break;
                    }
                    case 16: // PassTagsOp
                    {
                        uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        pos += 4 + (int)n * 4;
                        break;
                    }
                    case 44: // DefineStringOp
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
                        break;
                    }
                    case 46: pos += 12; break; // DrawIndexRangeOp
                    case 47: pos += 1; break;  // SrpBatchingOp
                    default:
                        throw new InvalidOperationException($"Unexpected opcode {op} at offset {pos - 1} (len={buf.Length})");
                }
            }
            return draws;
        }

        static int SkipDrawProperty(ReadOnlySpan<byte> buf, int pos)
        {
            pos += 4;
            byte kind = buf[pos++];
            return kind switch
            {
                0 => pos + 4,
                1 => pos + 16,
                2 => pos + 8 + 16,
                3 => pos + 4,
                4 => pos + 64,
                5 => pos + 8,
                6 or 8 => pos + 4 + 4 + (int)BitConverter.ToUInt32(buf.Slice(pos + 4, 4)) * (int)BitConverter.ToUInt32(buf.Slice(pos, 4)) * 4,
                7 => pos + 12,
                9 => pos + 4,
                _ => throw new InvalidOperationException($"Unexpected property kind {kind} at {pos - 1}"),
            };
        }

        List<(ulong Material, Matrix4x4 Model)> DrawVisibleAndCapture(Camera cam, SortingCriteria criteria = SortingCriteria.CommonOpaque, string passTag = "UniversalForward")
        {
            var ctx = new ScriptableRenderContext();
            Assert.True(cam.TryGetCullingParameters(out var cullParams));
            var culling = ctx.Cull(ref cullParams);
            var drawing = new DrawingSettings(new ShaderTagId(passTag), new SortingSettings(cam) { criteria = criteria })
            {
                enableInstancing = false,
                perObjectData = PerObjectData.None,
            };
            var filtering = new FilteringSettings(RenderQueueRange.opaque);
            var rlp = new RendererListParams(culling, drawing, filtering);
            var rl = ctx.CreateRendererList(ref rlp);
            var cb = new CommandBuffer();
            cb.DrawRendererList(rl);
            GfxStream.Flush();
            ctx.ExecuteCommandBuffer(cb);
            ctx.Submit();
            cb.Dispose();
            var ops = ReadDrawOps(GfxStream.Recorded);
            FrameBuilder.EndFrameShadowSlotCache();
            return ops;
        }

        [Fact]
        public void TransformReparentingAndCompactionInvalidateCachedDrawTableSlot()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("ReparentQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestReparent\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "ReparentMat", renderQueue = 2000 });

            var rootA = Track(new GameObject("RootA"));
            rootA.transform.position = new Vector3(1f, 0f, 0f);
            var rootB = Track(new GameObject("RootB"));
            rootB.transform.position = new Vector3(5f, 0f, 0f);

            var mr = MakeMeshRenderer("Child", new Vector3(1f, 0f, 0f), mesh, mat);
            mr.transform.SetParent(rootA.transform, false);

            var ops1 = DrawVisibleAndCapture(cam);
            Assert.Single(ops1);
            Assert.Equal(2f, ops1[0].Model.m03, 3);

            // Reparenting updates TransformWorld handle via rw_renderer_set_transform; cached slot must invalidate.
            mr.transform.SetParent(rootB.transform, false);
            var ops2 = DrawVisibleAndCapture(cam);
            Assert.Single(ops2);
            Assert.Equal(6f, ops2[0].Model.m03, 3);

            // Churn sibling children under rootB so hierarchy compaction runs, then move rootB.
            for (int i = 0; i < 40; i++)
            {
                var tmp = new GameObject($"Tmp{i}");
                tmp.transform.SetParent(rootB.transform, false);
                Object.DestroyImmediate(tmp);
            }
            rootB.transform.position = new Vector3(7f, 0f, 0f);
            var ops3 = DrawVisibleAndCapture(cam);
            Assert.Single(ops3);
            Assert.Equal(8f, ops3[0].Model.m03, 3);

            // Adding a RectTransform under rootB sets HIERARCHY_FLAG_HAS_RECT; must still render at updated pose.
            var uiChild = Track(new GameObject("UiChild"));
            uiChild.AddComponent<RectTransform>();
            uiChild.transform.SetParent(rootB.transform, false);
            rootB.transform.position = new Vector3(-3f, 0f, 0f);
            var ops4 = DrawVisibleAndCapture(cam);
            Assert.Single(ops4);
            Assert.Equal(-2f, ops4[0].Model.m03, 3);
        }

        [Fact]
        public void StaticBatchRootMovementPreservesNonCombinedLocalOffset()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("SbQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestSbRoot\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "SbMat", renderQueue = 2000 });

            var root = Track(new GameObject("SbRoot"));
            root.transform.position = new Vector3(2f, 0f, 0f);
            var mr = MakeMeshRenderer("NonCombinedSb", new Vector3(5f, 0f, 0f), mesh, mat);
            mr.m_StaticBatched = true;
            mr.m_StaticBatchRoot = root.transform;
            mr.m_StaticBatchLocal = Matrix4x4.Translate(new Vector3(3f, 0f, 0f));
            mr.m_StaticBatchLocalBounds = mesh.bounds;

            // Frame 1: root at x=2 + local offset x=3 => world x=5.
            var ops1 = DrawVisibleAndCapture(cam);
            Assert.Single(ops1);
            Assert.Equal(5f, ops1[0].Model.m03, 3);

            // Move root to x=4: non-combined static batch must keep local offset x=3 => world x=7.
            root.transform.position = new Vector3(4f, 0f, 0f);
            var ops2 = DrawVisibleAndCapture(cam);
            Assert.Single(ops2);
            Assert.Equal(7f, ops2[0].Model.m03, 3);
        }

        [Fact]
        public void RendererCompactionBetweenCullAndDrawFallsBackSafely()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("CompactQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestCompact\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var matA = Track(new Material(shader) { name = "CompactA", renderQueue = 2000 });
            var matB = Track(new Material(shader) { name = "CompactB", renderQueue = 2001 });

            var rRemoved = MakeMeshRenderer("Removed", new Vector3(-2f, 0f, 0f), mesh, matA);
            var rSurviving = MakeMeshRenderer("Surviving", new Vector3(2f, 0f, 0f), mesh, matB);

            var ctx = new ScriptableRenderContext();
            Assert.True(cam.TryGetCullingParameters(out var cullParams));
            var culling = ctx.Cull(ref cullParams);

            // Destroy the earlier renderer and compact OrderedRenderers BEFORE DrawRendererList runs.
            Object.DestroyImmediate(rRemoved.gameObject);
            RenderRegistry.Renderers.CompactNowForTests();

            var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
            {
                criteria = SortingCriteria.CommonOpaque,
            })
            {
                enableInstancing = false,
                perObjectData = PerObjectData.None,
            };
            var filtering = new FilteringSettings(RenderQueueRange.opaque);
            var rlp = new RendererListParams(culling, drawing, filtering);
            var rl = ctx.CreateRendererList(ref rlp);
            var cb = new CommandBuffer();
            cb.DrawRendererList(rl);
            GfxStream.Flush();
            ctx.ExecuteCommandBuffer(cb);
            ctx.Submit();
            cb.Dispose();

            var ops = ReadDrawOps(GfxStream.Recorded);
            Assert.Single(ops);
            Assert.Equal(2f, ops[0].Model.m03, 3);
            Assert.NotNull(rSurviving);
        }

        [Fact]
        public void SortingCriteriaNonePreservesCollectionOrderWithMixedNativeAndFallback()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("NoneSortQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestNoneSort\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var matA = Track(new Material(shader) { name = "MatA", renderQueue = 2000 });
            var matB = Track(new Material(shader) { name = "MatB", renderQueue = 2000 });
            var matC = Track(new Material(shader) { name = "MatC", renderQueue = 2000 });

            // R1 (native) -> R2 (fallback via MPB) -> R3 (native)
            MakeMeshRenderer("R1", new Vector3(-2f, 0f, 0f), mesh, matA);
            var r2 = MakeMeshRenderer("R2", new Vector3(0f, 0f, 0f), mesh, matB);
            var mpb = new MaterialPropertyBlock();
            mpb.SetFloat("_Val", 1f);
            r2.SetPropertyBlock(mpb);
            MakeMeshRenderer("R3", new Vector3(2f, 0f, 0f), mesh, matC);

            // Frame 1 and Frame 2 must preserve exact collection order (-2, 0, +2).
            for (int frame = 0; frame < 2; frame++)
            {
                var ops = DrawVisibleAndCapture(cam, SortingCriteria.None);
                Assert.Equal(3, ops.Count);
                Assert.Equal(-2f, ops[0].Model.m03, 3);
                Assert.Equal(0f, ops[1].Model.m03, 3);
                Assert.Equal(2f, ops[2].Model.m03, 3);
            }
        }

        [Fact]
        public void MixedReplayReRegistersPendingMaterialsAfterMidReplayFlushWithoutRlm()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("FlushQuad");
            var shaderNative = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestMixedFlushNative\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var shaderMid = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestMixedFlushMid\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            // Queues 2000 (native seg 1) -> 2001 (2 fallback renderers triggering mid-replay flush) -> 2002 (native seg 2).
            var mat1 = Track(new Material(shaderNative) { name = "Seg1Mat", renderQueue = 2000 });
            var matMid = Track(new Material(shaderMid) { name = "SegMidMat", renderQueue = 2001, enableInstancing = true });
            var mat2 = Track(new Material(shaderNative) { name = "Seg2Mat", renderQueue = 2002 });

            MakeMeshRenderer("Seg1", new Vector3(-4f, 0f, 0f), mesh, mat1);
            // Put SegMid1 & SegMid2 under a RectTransform parent so they route to DrawSlotFallback
            // while keeping HasNoPropertyBlocks == true (entering CanAutoInstance during replay).
            var rectRoot = Track(new GameObject("MidRectRoot"));
            rectRoot.AddComponent<RectTransform>();
            var rMid1 = MakeMeshRenderer("SegMid1", new Vector3(-1f, 0f, 0f), mesh, matMid);
            rMid1.transform.SetParent(rectRoot.transform, false);
            var rMid2 = MakeMeshRenderer("SegMid2", new Vector3(1f, 0f, 0f), mesh, matMid);
            rMid2.transform.SetParent(rectRoot.transform, false);
            MakeMeshRenderer("Seg2", new Vector3(4f, 0f, 0f), mesh, mat2);

            // Warm Frame 1 (instancing off so ShaderDeclarations is not cached for shaderMid yet).
            DrawVisibleAndCapture(cam);
            ShaderDeclarations.ResetForTests();

            // Wrap ShaderDeclarations.s_CallForTests so querying shaderMid inside ReplayNativeMixedList's
            // fallback auto-instancing check flushes GfxStream mid-replay between native Seg1 and Seg2
            // (with default renderingLayerMask, so mixRlmStrId == 0).
            var innerDecl = ShaderDeclarations.s_CallForTests;
            bool flushedMidReplay = false;
            ShaderDeclarations.s_CallForTests = (method, request) =>
            {
                if (!flushedMidReplay && request != null && request.Contains("Unbound/TestMixedFlushMid", StringComparison.Ordinal))
                {
                    flushedMidReplay = true;
                    GfxStream.Flush();
                }
                return innerDecl(method, request);
            };
            try
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                {
                    criteria = SortingCriteria.CommonOpaque,
                })
                {
                    enableInstancing = true,
                    perObjectData = PerObjectData.None,
                };
                var filtering = new FilteringSettings(RenderQueueRange.opaque);
                var rlp = new RendererListParams(culling, drawing, filtering);
                var rl = ctx.CreateRendererList(ref rlp);
                var cb = new CommandBuffer();
                cb.DrawRendererList(rl);
                GfxStream.Flush();
                uint epochStart = GfxStream.CurrentStreamEpoch;
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();

                // Confirm the fallback segment actually flushed GfxStream mid-replay.
                Assert.True(flushedMidReplay, "Expected mid-replay flush inside fallback segment");
                uint epochAfterReplay = GfxStream.CurrentStreamEpoch;
                Assert.NotEqual(epochStart, epochAfterReplay);

                // After replay, Seg2's material handle MUST be registered in GfxStream's pending materials
                // so FlushForMaterial(mat2) advances CurrentStreamEpoch!
                GfxStream.FlushForMaterial(mat2.Sync(profileDraw: false));
                Assert.NotEqual(epochAfterReplay, GfxStream.CurrentStreamEpoch);
            }
            finally
            {
                ShaderDeclarations.s_CallForTests = innerDecl;
            }
        }
    }
}
