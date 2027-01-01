using System;
using System.Collections.Generic;
using System.Linq;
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
            System.Runtime.CompilerServices.RuntimeHelpers.RunClassConstructor(typeof(CanvasSystem).TypeHandle);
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
            Assert.Equal(200, Marshal.SizeOf<NativeDrawEntry>());
            Assert.Equal(32, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.StateMat)));
            Assert.Equal(40, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.Triangles)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.QueueKey)));
            Assert.Equal(60, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.ShaderIdKey)));
            Assert.Equal(64, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.SubmeshOrIndexStart)));
            Assert.Equal(128, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.TaggedBlockIdx)));
            Assert.Equal(132, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.MaterialInstanceId)));
            Assert.Equal(136, (int)Marshal.OffsetOf<NativeDrawEntry>(nameof(NativeDrawEntry.Model)));

            Assert.Equal(36, Marshal.SizeOf<NativeStateOverride>());
            Assert.Equal(4, (int)Marshal.OffsetOf<NativeStateOverride>(nameof(NativeStateOverride.OffsetUnits)));
            Assert.Equal(8, (int)Marshal.OffsetOf<NativeStateOverride>(nameof(NativeStateOverride.OffsetFactor)));
            Assert.Equal(12, (int)Marshal.OffsetOf<NativeStateOverride>(nameof(NativeStateOverride.Blend)));
            Assert.Equal(28, (int)Marshal.OffsetOf<NativeStateOverride>(nameof(NativeStateOverride.Stencil)));

            Assert.Equal(96, Marshal.SizeOf<NativeSortKey>());
            Assert.Equal(8, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.QueueDist)));
            Assert.Equal(40, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.Sequence)));
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.ShaderId)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.Index)));
            Assert.Equal(64, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.Distance)));
            Assert.Equal(84, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.GroupLevelCount)));
            Assert.Equal(88, (int)Marshal.OffsetOf<NativeSortKey>(nameof(NativeSortKey.MaterialInstanceId)));

            Assert.Equal(72, Marshal.SizeOf<NativeShadowEmitParams>());
            Assert.Equal(0, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.SequenceStart)));
            Assert.Equal(32, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.DefaultRenderingLayerMask)));
            Assert.Equal(36, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.RenderingLayerStrId)));
            Assert.Equal(46, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.DirectSubmit)));
            Assert.Equal(53, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.HasScissor)));
            Assert.Equal(56, (int)Marshal.OffsetOf<NativeShadowEmitParams>(nameof(NativeShadowEmitParams.Scissor)));

            Assert.Equal(120, Marshal.SizeOf<NativeVisibleEmitParams>());
            Assert.Equal(0, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.SequenceStart)));
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CamPos)));
            Assert.Equal(60, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CamAxis)));
            Assert.Equal(84, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.AxisMode)));
            Assert.Equal(88, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.DirectSubmit)));
            Assert.Equal(90, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.HasScissor)));
            Assert.Equal(91, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.IncludeShadowsOnly)));
            Assert.Equal(92, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CullPlaneCount)));
            Assert.Equal(96, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.Scissor)));
            Assert.Equal(112, (int)Marshal.OffsetOf<NativeVisibleEmitParams>(nameof(NativeVisibleEmitParams.CullPlanes)));

            Assert.Equal(88, Marshal.SizeOf<NativeEmitSegment>());
            Assert.Equal(48, (int)Marshal.OffsetOf<NativeEmitSegment>(nameof(NativeEmitSegment.FirstMaterial)));
            Assert.Equal(64, (int)Marshal.OffsetOf<NativeEmitSegment>(nameof(NativeEmitSegment.FirstSrpKey)));

            Assert.Equal(136, Marshal.SizeOf<NativeShadowEmitResult>());
            Assert.Equal(0, (int)Marshal.OffsetOf<NativeShadowEmitResult>(nameof(NativeShadowEmitResult.NextSequence)));
            Assert.Equal(8, (int)Marshal.OffsetOf<NativeShadowEmitResult>(nameof(NativeShadowEmitResult.StreamBytesPtr)));
            Assert.Equal(104, (int)Marshal.OffsetOf<NativeShadowEmitResult>(nameof(NativeShadowEmitResult.SubmittedDirect)));

            Assert.Equal(48, Marshal.SizeOf<NativeSortingGroupDesc>());
            Assert.Equal(16, Marshal.SizeOf<NativeSortLevel>());
            Assert.Equal(204, Marshal.SizeOf<NativeDrawStringIds>());
            Assert.Equal(344, Marshal.SizeOf<NativeSlotLighting>());
            Assert.Equal(352, Marshal.SizeOf<NativeBuiltinLight>());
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
                    case 1: pos += 16; break; // BeginFrameOp
                    case 2: break; // EndFrameOp
                    case 3: pos += 24; break; // SetTargetOp
                    case 4: pos += 25; break; // ClearOp
                    case 5: pos += 16; break; // ViewportOp
                    case 6: // CameraOp
                    {
                        uint flags = BitConverter.ToUInt32(buf.Slice(pos + 128, 4));
                        pos += 132 + ((flags & 512) != 0 ? 8 : 0);
                        break;
                    }
                    case 7: pos = SkipDrawProperty(buf, pos); break; // GlobalOp
                    case 8: pos += 5; break; // KeywordOp
                    case 9: // DrawOp
                    {
                        ulong mat = BitConverter.ToUInt64(buf.Slice(pos + 12, 8));
                        var m = new Matrix4x4();
                        int mPos = pos + 24;
                        for (int i = 0; i < 16; i++)
                            m[i] = BitConverter.ToSingle(buf.Slice(mPos + i * 4, 4));
                        draws.Add((mat, m));
                        pos += 24 + 64 + 16 + 8;
                        byte flags = buf[pos++];
                        pos += 16;
                        if ((flags & 128) != 0)
                        {
                            pos += 4;
                        }
                        else if ((flags & 32) == 0)
                        {
                            uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                            pos += 4;
                            for (uint i = 0; i < n; i++) pos = SkipDrawProperty(buf, pos);
                        }
                        break;
                    }
                    case 15: pos += 4; break; // RenderPipelineOp
                    case 16: // PassTagsOp
                    {
                        uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        pos += 4 + (int)n * 4;
                        break;
                    }
                    case 17: pos += 8; break; // DepthBiasOp
                    case 18: // StateOverrideOp
                    {
                        byte has = buf[pos++];
                        if (has != 0) pos += 35;
                        break;
                    }
                    case 19: pos += 1; break; // ColorSpaceOp
                    case 40: pos += 10; break; // ShadowSamplingModeOp
                    case 41: pos += 4; break; // DefaultRenderingLayerOp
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
                    case 48: pos += 1; break;  // ViewportTagOp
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
                6 => pos + 8 + (int)BitConverter.ToUInt32(buf.Slice(pos + 4, 4)) * 4,
                7 => pos + 12,
                8 => pos + 12 + (int)BitConverter.ToUInt32(buf.Slice(pos + 8, 4)) * 4,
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

        [Fact]
        public void VisiblePassBackToFrontTransparencySortModesAndRendererPriority()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            cam.transform.position = Vector3.zero;
            cam.transform.rotation = Quaternion.identity;
            cam.fieldOfView = 90f;
            var mesh = MakeQuadMesh("TransQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestTransSort\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "TransMat", renderQueue = 3000 });

            // Three distinct permutations across modes (all well inside camera frustum):
            // A (4.5,0,10):   Perspective dist^2 = 120.25; Ortho Z = 10.0; CustomAxis +X = 4.5
            // B (0,0,10.8):   Perspective dist^2 = 116.64; Ortho Z = 10.8; CustomAxis +X = 0.0
            // C (-4.5,0,10.4): Perspective dist^2 = 128.41; Ortho Z = 10.4; CustomAxis +X = -4.5
            var rA = MakeMeshRenderer("A", new Vector3(4.5f, 0f, 10f), mesh, mat);
            var rB = MakeMeshRenderer("B", new Vector3(0f, 0f, 10.8f), mesh, mat);
            var rC = MakeMeshRenderer("C", new Vector3(-4.5f, 0f, 10.4f), mesh, mat);

            List<(ulong Material, Matrix4x4 Model)> DrawTrans(SortingCriteria criteria)
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                {
                    criteria = criteria,
                })
                {
                    enableInstancing = false,
                    perObjectData = PerObjectData.None,
                };
                var filtering = new FilteringSettings(RenderQueueRange.transparent);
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

            // 1. Perspective BackToFront: farthest sqrMagnitude first -> C (128.41), A (120.25), B (116.64)
            cam.transparencySortMode = TransparencySortMode.Perspective;
            for (int frame = 0; frame < 2; frame++)
            {
                var ops = DrawTrans(SortingCriteria.CommonTransparent);
                Assert.Equal(3, ops.Count);
                Assert.Equal(-4.5f, ops[0].Model.m03, 3);
                Assert.Equal(4.5f, ops[1].Model.m03, 3);
                Assert.Equal(0f, ops[2].Model.m03, 3);
            }

            // 2. Orthographic BackToFront: farthest along +Z first -> B (10.8), C (10.4), A (10.0)
            cam.transparencySortMode = TransparencySortMode.Orthographic;
            for (int frame = 0; frame < 2; frame++)
            {
                var ops = DrawTrans(SortingCriteria.CommonTransparent);
                Assert.Equal(3, ops.Count);
                Assert.Equal(0f, ops[0].Model.m03, 3);
                Assert.Equal(-4.5f, ops[1].Model.m03, 3);
                Assert.Equal(4.5f, ops[2].Model.m03, 3);
            }

            // 3. CustomAxis (+X) BackToFront: largest X first -> A (4.5), B (0), C (-4.5)
            cam.transparencySortMode = TransparencySortMode.CustomAxis;
            cam.transparencySortAxis = Vector3.right;
            for (int frame = 0; frame < 2; frame++)
            {
                var ops = DrawTrans(SortingCriteria.CommonTransparent);
                Assert.Equal(3, ops.Count);
                Assert.Equal(4.5f, ops[0].Model.m03, 3);
                Assert.Equal(0f, ops[1].Model.m03, 3);
                Assert.Equal(-4.5f, ops[2].Model.m03, 3);
            }

            // 4. RendererPriority control: lower priority draws first even when closer.
            rA.rendererPriority = 30;
            rB.rendererPriority = -10;
            rC.rendererPriority = 5;
            var priOps = DrawTrans(SortingCriteria.RendererPriority | SortingCriteria.RenderQueue);
            Assert.Equal(3, priOps.Count);
            Assert.Equal(0f, priOps[0].Model.m03, 3);    // B (-10)
            Assert.Equal(-4.5f, priOps[1].Model.m03, 3); // C (5)
            Assert.Equal(4.5f, priOps[2].Model.m03, 3);  // A (30)
        }

        [Fact]
        public void VisiblePassSortingGroupNestedSortAtRootDisabledAndLayerRange()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("SgQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestSg\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "SgMat", renderQueue = 3000 });

            // Group A (order 20) contains child A1 (order 1) and nested group N (order -5, sortAtRoot = false) containing N1.
            // Group B (order 10) contains child B1 (order 99).
            var goGroupA = Track(new GameObject("GroupA"));
            goGroupA.transform.position = new Vector3(0f, 0f, 0f);
            var sgA = goGroupA.AddComponent<SortingGroup>();
            sgA.sortingOrder = 20;

            var rA1 = MakeMeshRenderer("A1", new Vector3(1f, 0f, 0f), mesh, mat);
            rA1.transform.SetParent(goGroupA.transform, false);
            rA1.sortingOrder = 1;

            var goNested = Track(new GameObject("Nested"));
            goNested.transform.SetParent(goGroupA.transform, false);
            var sgNested = goNested.AddComponent<SortingGroup>();
            sgNested.sortingOrder = -5;
            sgNested.sortAtRoot = false;

            var rN1 = MakeMeshRenderer("N1", new Vector3(2f, 0f, 0f), mesh, mat);
            rN1.transform.SetParent(goNested.transform, false);

            var goGroupB = Track(new GameObject("GroupB"));
            goGroupB.transform.position = new Vector3(0f, 0f, 0f);
            var sgB = goGroupB.AddComponent<SortingGroup>();
            sgB.sortingOrder = 10;

            var rB1 = MakeMeshRenderer("B1", new Vector3(3f, 0f, 0f), mesh, mat);
            rB1.transform.SetParent(goGroupB.transform, false);
            rB1.sortingOrder = 99;

            List<(ulong Material, Matrix4x4 Model)> DrawWithRange(SortingLayerRange layerRange)
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                {
                    criteria = SortingCriteria.CommonTransparent,
                })
                {
                    enableInstancing = false,
                    perObjectData = PerObjectData.None,
                };
                var filtering = new FilteringSettings(RenderQueueRange.transparent)
                {
                    sortingLayerRange = layerRange,
                };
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

            // Nested sortAtRoot == false: Group B (order 10) -> Group A (order 20: Nested -5 before A1 +1) => B1 (3), N1 (2), A1 (1)
            for (int frame = 0; frame < 2; frame++)
            {
                var ops = DrawWithRange(SortingLayerRange.all);
                Assert.Equal(3, ops.Count);
                Assert.Equal(3f, ops[0].Model.m03, 3);
                Assert.Equal(2f, ops[1].Model.m03, 3);
                Assert.Equal(1f, ops[2].Model.m03, 3);
            }

            // Control: flip sgNested.sortAtRoot = true -> Nested (-5) escapes Group A and sorts BEFORE Group B (10)!
            // Order becomes: N1 (2), B1 (3), A1 (1)
            sgNested.sortAtRoot = true;
            var rootOps = DrawWithRange(SortingLayerRange.all);
            Assert.Equal(3, rootOps.Count);
            Assert.Equal(2f, rootOps[0].Model.m03, 3);
            Assert.Equal(3f, rootOps[1].Model.m03, 3);
            Assert.Equal(1f, rootOps[2].Model.m03, 3);

            // Control: disabling sgB lets rB1 (own order 99) sort AFTER Group A (order 20): N1 (2), A1 (1), B1 (3)
            sgB.enabled = false;
            var disOps = DrawWithRange(SortingLayerRange.all);
            Assert.Equal(3, disOps.Count);
            Assert.Equal(2f, disOps[0].Model.m03, 3);
            Assert.Equal(1f, disOps[1].Model.m03, 3);
            Assert.Equal(3f, disOps[2].Model.m03, 3);
        }

        [Fact]
        public void VisiblePassPerObjectDataEmitsLightsAndLightmapsNatively()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("PodQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestPod\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "PodMat", renderQueue = 2000 });

            // Two renderers: rNear is inside point light range (0,0,0), rFar is outside (6,0,0) and well inside frustum.
            var rNear = MakeMeshRenderer("NearLit", new Vector3(0f, 0f, 0f), mesh, mat);
            var rFar = MakeMeshRenderer("FarUnlit", new Vector3(6f, 0f, 0f), mesh, mat);

            var lightGo = Track(new GameObject("PointLight"));
            lightGo.transform.position = new Vector3(0f, 0f, -1f);
            var point = lightGo.AddComponent<Light>();
            point.type = LightType.Point;
            point.range = 5f;
            point.intensity = 2f;

            var lmTex = Track(new Texture2D(4, 4));
            var prevLightmaps = LightmapSettings.lightmaps;
            try
            {
                LightmapSettings.lightmaps = new[] { new LightmapData { lightmapColor = lmTex } };
                rNear.lightmapIndex = 0;
                rNear.lightmapScaleOffset = new Vector4(0.5f, 0.5f, 0.25f, 0.75f);

                for (int frame = 0; frame < 2; frame++)
                {
                    var ctx = new ScriptableRenderContext();
                    Assert.True(cam.TryGetCullingParameters(out var cullParams));
                    var culling = ctx.Cull(ref cullParams);
                    var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                    {
                        criteria = SortingCriteria.CommonOpaque,
                    })
                    {
                        enableInstancing = false,
                        perObjectData = PerObjectData.LightData | PerObjectData.LightIndices | PerObjectData.Lightmaps,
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
                    var bytes = GfxStream.Recorded;
                    var ops = ReadDrawOps(bytes);
                    Assert.Equal(2, ops.Count);

                    // Verify native draw table emitted LIGHTMAP_ON + unity_LightData + unity_LightmapST directly into GfxStream.
                    Assert.True(GfxStream.TryGetInternedPropertyId(Shader.PropertyToID("unity_LightData")) != 0);
                    Assert.True(GfxStream.TryGetInternedPropertyId(Shader.PropertyToID("unity_LightmapST")) != 0);
                    FrameBuilder.EndFrameShadowSlotCache();
                }
            }
            finally
            {
                LightmapSettings.lightmaps = prevLightmaps;
                Assert.NotNull(rFar);
            }
        }

        [Fact]
        public void BuiltinForwardNativePassEmitsOpaqueTransparentAndForwardAddLights()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            FrameBuilder.EnsureRegistered();
            GraphicsSettings.defaultRenderPipeline = null;

            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var prevPixelLights = QualitySettings.pixelLightCount;
            try
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = name => JsonSerializer.Serialize(new
                {
                    shader = name,
                    found = true,
                    tags = new Dictionary<string, string>(),
                    passes = new[]
                    {
                        new { name = "BASE", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                        new { name = "ADD", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardAdd" } },
                    },
                });
                QualitySettings.pixelLightCount = 4;

                var cam = MakeCamera();
                cam.enabled = false;
                cam.allowHDR = false;
                cam.allowMSAA = false;
                cam.clearFlags = CameraClearFlags.SolidColor;
                var target = Track(new RenderTexture(16, 16, 16));
                cam.targetTexture = target;

                var mesh = MakeQuadMesh("BuiltinQuad");
                var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinNative\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } Pass { Tags { \"LightMode\"=\"ForwardAdd\" } } } }"));
                var opqMat = Track(new Material(shader) { name = "OpqMat", renderQueue = 2000 });
                var trnMat = Track(new Material(shader) { name = "TrnMat", renderQueue = 3000 });

                // Opaque near (z=-2) before far (z=2); Transparent far (z=3) before near (z=-3).
                MakeMeshRenderer("OpqFar", new Vector3(1f, 0f, 2f), mesh, opqMat);
                MakeMeshRenderer("OpqNear", new Vector3(-1f, 0f, -2f), mesh, opqMat);
                MakeMeshRenderer("TrnNear", new Vector3(-2f, 0f, -3f), mesh, trnMat);
                MakeMeshRenderer("TrnFar", new Vector3(2f, 0f, 3f), mesh, trnMat);

                var pointGo = Track(new GameObject("BuiltinPoint"));
                pointGo.transform.position = new Vector3(-1f, 0f, -2f);
                var point = pointGo.AddComponent<Light>();
                point.type = LightType.Point;
                point.range = 10f;
                point.intensity = 1.5f;

                for (int frame = 0; frame < 2; frame++)
                {
                    GfxStream.Flush();
                    cam.Render();
                    var ops = ReadDrawOps(GfxStream.Recorded);
                    // 4 ForwardBase draws + 4 ForwardAdd draws (point light covers all 4 quads) = 8 draws.
                    Assert.Equal(8, ops.Count);
                    // Opaque front-to-back: OpqNear (-1) + its ForwardAdd (-1), then OpqFar (1) + its ForwardAdd (1).
                    Assert.Equal(-1f, ops[0].Model.m03, 3);
                    Assert.Equal(-1f, ops[1].Model.m03, 3);
                    Assert.Equal(1f, ops[2].Model.m03, 3);
                    Assert.Equal(1f, ops[3].Model.m03, 3);
                    // Transparent back-to-front: TrnFar (2) + its ForwardAdd (2), then TrnNear (-2) + its ForwardAdd (-2).
                    Assert.Equal(2f, ops[4].Model.m03, 3);
                    Assert.Equal(2f, ops[5].Model.m03, 3);
                    Assert.Equal(-2f, ops[6].Model.m03, 3);
                    Assert.Equal(-2f, ops[7].Model.m03, 3);
                    FrameBuilder.EndFrameShadowSlotCache();
                }
            }
            finally
            {
                QualitySettings.pixelLightCount = prevPixelLights;
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
            }
        }

        [Fact]
        public void SteadyStateTransparentWithSortingGroupAndPerObjectLightsZeroManagedAllocations()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("ZeroAllocTransQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestZeroAllocTrans\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "ZeroAllocTransMat", renderQueue = 3000 });

            var sgGo = Track(new GameObject("ZeroAllocSg"));
            var sg = sgGo.AddComponent<SortingGroup>();
            sg.sortingOrder = 5;
            for (int i = 0; i < 8; i++)
            {
                var mr = MakeMeshRenderer($"T{i}", new Vector3(i * 0.5f, 0f, i * 0.25f), mesh, mat);
                mr.transform.SetParent(sgGo.transform, false);
            }

            var lightGo = Track(new GameObject("ZeroAllocPoint"));
            lightGo.transform.position = new Vector3(1f, 0f, -1f);
            var point = lightGo.AddComponent<Light>();
            point.type = LightType.Point;
            point.range = 10f;

            var ctx = new ScriptableRenderContext();
            var cb = new CommandBuffer();
            Assert.True(cam.TryGetCullingParameters(out var cullParams));
            var culling = ctx.Cull(ref cullParams);
            var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
            {
                criteria = SortingCriteria.CommonTransparent,
            })
            {
                enableInstancing = false,
                perObjectData = PerObjectData.LightData | PerObjectData.LightIndices,
            };
            var filtering = new FilteringSettings(RenderQueueRange.transparent);
            var rlp = new RendererListParams(culling, drawing, filtering);
            var rl = ctx.CreateRendererList(ref rlp);

            // Warm up steady state.
            for (int w = 0; w < 3; w++)
            {
                cb.Clear();
                cb.DrawRendererList(rl);
                GfxStream.Flush();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                FrameBuilder.EndFrameShadowSlotCache();
            }

            long before = GC.GetAllocatedBytesForCurrentThread();
            cb.Clear();
            cb.DrawRendererList(rl);
            GfxStream.Flush();
            ctx.ExecuteCommandBuffer(cb);
            ctx.Submit();
            long after = GC.GetAllocatedBytesForCurrentThread();
            cb.Dispose();

            Assert.Equal(0L, after - before);
        }

        [Fact]
        public void AddingRendererUnderExistingSortingGroupSyncsNatively()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("LateSgQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestLateSg\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "LateSgMat", renderQueue = 3000 });

            var goGroupA = Track(new GameObject("LateGroupA"));
            var sgA = goGroupA.AddComponent<SortingGroup>();
            sgA.sortingOrder = 5;

            var rA1 = MakeMeshRenderer("A1", new Vector3(-2f, 0f, 0f), mesh, mat);
            rA1.transform.SetParent(goGroupA.transform, false);
            rA1.sortingOrder = 10;

            var rOutside = MakeMeshRenderer("Outside", new Vector3(2f, 0f, 0f), mesh, mat);
            rOutside.sortingOrder = 10; // Outside group order 10 > Group A order 5.

            List<(ulong Material, Matrix4x4 Model)> DrawTrans()
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                {
                    criteria = SortingCriteria.CommonTransparent,
                })
                {
                    enableInstancing = false,
                    perObjectData = PerObjectData.None,
                };
                var filtering = new FilteringSettings(RenderQueueRange.transparent);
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

            // Warm SortingGroup sync before adding the new child renderer.
            var ops1 = DrawTrans();
            Assert.Equal(2, ops1.Count);
            Assert.Equal(-2f, ops1[0].Model.m03, 3);
            Assert.Equal(2f, ops1[1].Model.m03, 3);

            // Add a brand-new renderer directly under existing GroupA (own order 99, but enclosed by GroupA order 5!).
            var rLate = Track(new GameObject("LateChild"));
            rLate.transform.SetParent(goGroupA.transform, false);
            rLate.transform.position = new Vector3(0f, 0f, 0f);
            rLate.AddComponent<MeshFilter>().sharedMesh = mesh;
            var mrLate = rLate.AddComponent<MeshRenderer>();
            mrLate.sharedMaterial = mat;
            mrLate.sortingOrder = 99;

            // Must sort inside GroupA (order 5) BEFORE Outside (order 10), even though mrLate.sortingOrder == 99!
            var ops2 = DrawTrans();
            Assert.Equal(3, ops2.Count);
            Assert.Equal(-2f, ops2[0].Model.m03, 3); // A1 (GroupA 5, child 10)
            Assert.Equal(0f, ops2[1].Model.m03, 3);  // LateChild (GroupA 5, child 99)
            Assert.Equal(2f, ops2[2].Model.m03, 3);  // Outside (order 10)
        }

        [Fact]
        public void BuiltinMaterialShaderSwitchInvalidatesCachedDrawTable()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            FrameBuilder.EnsureRegistered();
            GraphicsSettings.defaultRenderPipeline = null;

            var prevPassCall = ShaderPassInfo.s_CallForTests;
            var prevPixelLights = QualitySettings.pixelLightCount;
            try
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = name =>
                {
                    bool hasAdd = name.Contains("TestBuiltinLit", StringComparison.Ordinal);
                    object[] passes = hasAdd
                        ? new object[]
                        {
                            new { name = "BASE", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                            new { name = "ADD", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardAdd" } },
                        }
                        : new object[]
                        {
                            new { name = "BASE", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                        };
                    return JsonSerializer.Serialize(new
                    {
                        shader = name,
                        found = true,
                        tags = new Dictionary<string, string>(),
                        passes,
                    });
                };
                QualitySettings.pixelLightCount = 4;

                var cam = MakeCamera();
                cam.enabled = false;
                cam.allowHDR = false;
                cam.allowMSAA = false;
                cam.clearFlags = CameraClearFlags.SolidColor;
                var target = Track(new RenderTexture(16, 16, 16));
                cam.targetTexture = target;

                var mesh = MakeQuadMesh("SwitchQuad");
                var unlitShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinUnlit\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }"));
                var litShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinLit\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } Pass { Tags { \"LightMode\"=\"ForwardAdd\" } } } }"));
                var mat = Track(new Material(unlitShader) { name = "SwitchMat", renderQueue = 2000 });
                MakeMeshRenderer("Target", Vector3.zero, mesh, mat);

                var pointGo = Track(new GameObject("SwitchPoint"));
                pointGo.transform.position = new Vector3(0f, 0f, -1f);
                var point = pointGo.AddComponent<Light>();
                point.type = LightType.Point;
                point.range = 10f;

                // Frame 1 & 2 with Unlit shader (1 ForwardBase draw, no ForwardAdd).
                GfxStream.Flush();
                cam.Render();
                Assert.Single(ReadDrawOps(GfxStream.Recorded));
                FrameBuilder.EndFrameShadowSlotCache();

                // Switch shader to Lit (same queue 2000, same ForwardPasses.Count = 1, now has ForwardAdd!).
                mat.shader = litShader;
                GfxStream.Flush();
                cam.Render();
                Assert.Equal(2, ReadDrawOps(GfxStream.Recorded).Count);
                FrameBuilder.EndFrameShadowSlotCache();
            }
            finally
            {
                QualitySettings.pixelLightCount = prevPixelLights;
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
            }
        }

        [Fact]
        public void PerObjectDataLightDataOffsetPopulatedWithoutPriorFillLightIndices()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            const int testLayer = 29;
            var cam = MakeCamera();
            cam.cullingMask = 1 << testLayer;
            var mesh = MakeQuadMesh("LightOffsetQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestLightOffset\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "LightOffsetMat", renderQueue = 2000 });

            var r0 = MakeMeshRenderer("R0", new Vector3(-1f, 0f, 0f), mesh, mat);
            var r1 = MakeMeshRenderer("R1", new Vector3(1f, 0f, 0f), mesh, mat);
            r0.gameObject.layer = testLayer;
            r1.gameObject.layer = testLayer;

            var lightGo = Track(new GameObject("OffsetPoint"));
            lightGo.transform.position = new Vector3(0f, 0f, -1f);
            var point = lightGo.AddComponent<Light>();
            point.type = LightType.Point;
            point.range = 10f;
            point.cullingMask = 1 << testLayer;

            var ctx = new ScriptableRenderContext();
            Assert.True(cam.TryGetCullingParameters(out var cullParams));
            var culling = ctx.Cull(ref cullParams);
            // Do NOT call culling.FillLightAndReflectionProbeIndices before drawing!
            var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
            {
                criteria = SortingCriteria.None,
            })
            {
                enableInstancing = false,
                perObjectData = PerObjectData.LightData | PerObjectData.LightIndices,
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

            var bytes = GfxStream.Recorded;
            var ops = ReadDrawOps(bytes);
            Assert.Equal(2, ops.Count);

            // Inspect unity_LightData vectors in the stream: R0 gets offset 0 (count 1), R1 gets offset 1 (count 1)!
            uint lightDataStrId = GfxStream.TryGetInternedPropertyId(Shader.PropertyToID("unity_LightData"));
            Assert.NotEqual(0u, lightDataStrId);
            var lightDataVecs = ReadDrawVectorProps(bytes, lightDataStrId);
            Assert.Equal(2, lightDataVecs.Count);
            Assert.Equal(0f, lightDataVecs[0].x, 3);
            Assert.Equal(1f, lightDataVecs[0].y, 3);
            Assert.Equal(1f, lightDataVecs[1].x, 3);
            Assert.Equal(1f, lightDataVecs[1].y, 3);
            FrameBuilder.EndFrameShadowSlotCache();
        }

        [Fact]
        public void DynamicRendererMovingUpdatesLightProbesNatively()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = false;

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("ProbeMoveQuad");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestProbeMove\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "ProbeMoveMat", renderQueue = 2000 });
            var mr = MakeMeshRenderer("Mover", new Vector3(-2f, 0f, 0f), mesh, mat);
            mr.lightProbeUsage = LightProbeUsage.BlendProbes;

            // Build a probe set where x = -2 has high red DC (1.0) and x = +2.5 has low red DC (0.1).
            var probePositions = new[]
            {
                new Vector3(-2f, 0f, 0f),
                new Vector3(2.5f, 0f, 0f),
                new Vector3(0f, 4f, 0f),
                new Vector3(0f, 0f, 4f),
            };
            string probeJson = JsonSerializer.Serialize(new
            {
                positions = probePositions.SelectMany(p => new[] { p.x, p.y, p.z }),
                coefficients = probePositions.SelectMany(p => Enumerable.Range(0, 27).Select(k => k == 0 ? (p.x < 0f ? 1.0f : 0.1f) : 0f)),
                hullRays = Array.Empty<float>(),
                tetrahedra = Array.Empty<object>(),
            });
            var probes = Track(LightProbes.FromJson(JsonDocument.Parse(probeJson).RootElement));
            var prevProbes = LightmapSettings.lightProbes;
            try
            {
                LightmapSettings.lightProbes = probes;

                Vector4 DrawAndReadShAr()
                {
                    var ctx = new ScriptableRenderContext();
                    Assert.True(cam.TryGetCullingParameters(out var cullParams));
                    var culling = ctx.Cull(ref cullParams);
                    var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                    {
                        criteria = SortingCriteria.CommonOpaque,
                    })
                    {
                        enableInstancing = false,
                        perObjectData = PerObjectData.LightProbe,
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
                    var bytes = GfxStream.Recorded;
                    uint shArId = GfxStream.TryGetInternedPropertyId(Shader.PropertyToID("unity_SHAr"));
                    Assert.NotEqual(0u, shArId);
                    var vecs = ReadDrawVectorProps(bytes, shArId);
                    Assert.Single(vecs);
                    FrameBuilder.EndFrameShadowSlotCache();
                    return vecs[0];
                }

                // Frame 1 at x = -2 (red region): SHAr.w should be higher than at x = +2 (blue region).
                var shAtRed = DrawAndReadShAr();
                mr.transform.position = new Vector3(2.5f, 0f, 0f);
                var shAtBlue = DrawAndReadShAr();
                Assert.True(shAtRed.w > shAtBlue.w + 0.1f, $"Expected moving renderer to update light probe SHAr.w: red={shAtRed.w}, blue={shAtBlue.w}");
            }
            finally
            {
                LightmapSettings.lightProbes = prevProbes;
            }
        }

        static List<Vector4> ReadDrawVectorProps(ReadOnlySpan<byte> buf, uint targetPropStrId)
        {
            var values = new List<Vector4>();
            int pos = 0;
            while (pos < buf.Length)
            {
                byte op = buf[pos++];
                switch (op)
                {
                    case 3: pos += 24; break;
                    case 4: pos += 25; break;
                    case 5: pos += 16; break;
                    case 6:
                    {
                        uint flags = BitConverter.ToUInt32(buf.Slice(pos + 128, 4));
                        pos += 132 + ((flags & 512) != 0 ? 8 : 0);
                        break;
                    }
                    case 7: pos = SkipDrawProperty(buf, pos); break;
                    case 8: pos += 5; break;
                    case 9:
                    {
                        pos += 24 + 64 + 16 + 8;
                        byte flags = buf[pos++];
                        pos += 16;
                        if ((flags & 128) != 0)
                        {
                            pos += 4;
                        }
                        else if ((flags & 32) == 0)
                        {
                            uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                            pos += 4;
                            for (uint i = 0; i < n; i++)
                            {
                                uint strId = BitConverter.ToUInt32(buf.Slice(pos, 4));
                                byte kind = buf[pos + 4];
                                if (strId == targetPropStrId && kind == 1)
                                {
                                    values.Add(new Vector4(
                                        BitConverter.ToSingle(buf.Slice(pos + 5, 4)),
                                        BitConverter.ToSingle(buf.Slice(pos + 9, 4)),
                                        BitConverter.ToSingle(buf.Slice(pos + 13, 4)),
                                        BitConverter.ToSingle(buf.Slice(pos + 17, 4))));
                                }
                                pos = SkipDrawProperty(buf, pos);
                            }
                        }
                        break;
                    }
                    case 15: pos += 4; break;
                    case 16:
                    {
                        uint n = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        pos += 4 + (int)n * 4;
                        break;
                    }
                    case 19: pos += 1; break;
                    case 41: pos += 4; break;
                    case 44:
                    {
                        uint len = BitConverter.ToUInt32(buf.Slice(pos + 4, 4));
                        pos += 8 + (int)len;
                        break;
                    }
                    case 45:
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
                    case 46: pos += 12; break;
                    case 47: pos += 1; break;
                    default:
                        throw new InvalidOperationException($"Unexpected opcode {op} at offset {pos - 1} (len={buf.Length})");
                }
            }
            return values;
        }

        [Fact]
        public void FallbackMaterialQueueAndTrailMutationsInvalidateCachedDrawTableSlots()
        {
            Assert.True(RenderWorldNative.HasDrawTable, "libunbound_world DrawTable API should be loaded");
            using var mock = MockStandardPasses();
            var basePassCall = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.s_CallForTests = name =>
            {
                if (name == "Unbound/TestFallbackShadowOnly")
                {
                    return JsonSerializer.Serialize(new
                    {
                        shader = name,
                        found = true,
                        tags = new Dictionary<string, string>(),
                        dependencies = new Dictionary<string, string>(),
                        passes = new[]
                        {
                            new { name = "ShadowCaster", tags = new Dictionary<string, string> { ["LightMode"] = "ShadowCaster" } },
                        },
                    });
                }
                return basePassCall(name);
            };
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = true;

            var cam = MakeCamera();
            var forwardShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestFallbackQueue\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var shadowOnlyShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestFallbackShadowOnly\" { SubShader { Pass { Tags { \"LightMode\"=\"ShadowCaster\" } } } }"));
            var fallbackOnlyMat = Track(new Material(forwardShader) { name = "FallbackOnlyMat", renderQueue = 3000 });
            var psGo = Track(new GameObject("FallbackParticles"));
            psGo.transform.position = Vector3.zero;
            var ps = psGo.AddComponent<ParticleSystem>();
            var psr = psGo.GetComponent<ParticleSystemRenderer>();
            psr.sharedMaterial = fallbackOnlyMat;
            ps.Emit(1);

            long DrawOpaquePass()
            {
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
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
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                RenderStats.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();
                return RenderStats.LastDraws;
            }

            // 1) Transparent fallback material (queue 3000) is skipped during opaque pass (0..2500).
            Assert.Equal(0, DrawOpaquePass());

            // 2) Mutating fallback-only material renderQueue from 3000 -> 2000 MUST invalidate the
            //    cached DrawTable fallback envelope so the renderer draws in the opaque pass.
            fallbackOnlyMat.renderQueue = 2000;
            Assert.Equal(1, DrawOpaquePass());

            // 3) Switching shader to a pass-less shader genuinely caches DrawSlotSkip (hasPass=false),
            //    and switching back to forwardShader MUST invalidate DrawSlotSkip cleanly.
            fallbackOnlyMat.shader = shadowOnlyShader;
            Assert.Equal(0, DrawOpaquePass());
            fallbackOnlyMat.shader = forwardShader;
            Assert.Equal(1, DrawOpaquePass());

            // 4) int.MaxValue renderQueue must not overflow fbMaxEnc = fbMaxQ + 1.
            fallbackOnlyMat.renderQueue = int.MaxValue;
            Assert.Equal(0, DrawOpaquePass());

            // 5) Assigning trailMaterial and enabling ParticleSystem.trails.enabled on a system
            //    cached as DrawSlotSkip (shadowOnlyShader, hasPass=false) MUST invalidate the slot
            //    via Dirty() so the ribbon trail draw is emitted.
            fallbackOnlyMat.renderQueue = 2000;
            fallbackOnlyMat.shader = shadowOnlyShader;
            Assert.Equal(0, DrawOpaquePass());
            var trailMat = Track(new Material(forwardShader) { name = "FallbackTrailMat", renderQueue = 2000 });
            psr.trailMaterial = trailMat;
            var trails = ps.trails;
            trails.enabled = true;
            trails.mode = ParticleSystemTrailMode.Ribbon;
            ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startLifetime = 5f, startSize = 1f }, 1);
            ps.Emit(new ParticleSystem.EmitParams { position = Vector3.right, startLifetime = 5f, startSize = 1f }, 1);
            Assert.Equal(1, DrawOpaquePass());

            // 6) Destroying a ParticleSystemRenderer's sharedMaterial MUST invalidate the cached
            //    DrawTable slot and substitute Material.Error (opaque queue 2000) instead of DrawSlotSkip.
            trails.enabled = false;
            psr.trailMaterial = null;
            Assert.Equal(0, DrawOpaquePass());
            Object.DestroyImmediate(fallbackOnlyMat);
            Assert.Equal(1, DrawOpaquePass());
        }

        [Fact]
        public void DirectSubmitThresholdCoalescesSmallSegmentsIntoPendingStream()
        {
            Assert.False(FrameBuilder.ShouldDirectSubmitSegment(canDirectSubmit: false, streamPending: false, byteLen: 1024));
            Assert.True(FrameBuilder.ShouldDirectSubmitSegment(canDirectSubmit: true, streamPending: false, byteLen: 256));
            Assert.False(FrameBuilder.ShouldDirectSubmitSegment(canDirectSubmit: true, streamPending: true, byteLen: FrameBuilder.DirectSubmitMinBytes - 1));
            Assert.True(FrameBuilder.ShouldDirectSubmitSegment(canDirectSubmit: true, streamPending: true, byteLen: FrameBuilder.DirectSubmitMinBytes));
        }

        [Fact]
        public void TransparentTieBreaksBySignedMaterialInstanceIdThenSequence()
        {
            var shader = Shader.Find("Sprites/Default") ?? Shader.Create("Tests/TransparentTie", 3000);
            var matFirst = Track(new Material(shader));
            var matSecond = Track(new Material(shader));
            var goFirst = Track(new GameObject("TransparentFirst"));
            var rFirst = goFirst.AddComponent<MeshRenderer>();
            var goSecond = Track(new GameObject("TransparentSecond"));
            var rSecond = goSecond.AddComponent<MeshRenderer>();

            int origMatFirstId = matFirst.m_InstanceID;
            int origMatSecondId = matSecond.m_InstanceID;
            try
            {
                // 1. Different materials: signed Material instance ID ascending wins even when
                //    Sequence is opposite (matches Unity 6000.0.71f1).
                matFirst.m_InstanceID = 250;
                matSecond.m_InstanceID = -120;

                var a = new FrameBuilder.DrawItem
                {
                    Renderer = rFirst,
                    Material = matFirst,
                    Queue = 3000,
                    SortingLayer = 0,
                    SortingOrder = 0,
                    Distance = 12.5f,
                    Sequence = 1,
                };
                var b = new FrameBuilder.DrawItem
                {
                    Renderer = rSecond,
                    Material = matSecond,
                    Queue = 3000,
                    SortingLayer = 0,
                    SortingOrder = 0,
                    Distance = 12.5f,
                    Sequence = 2,
                };

                Assert.True(
                    FrameBuilder.CompareForList(in b, in a, SortingCriteria.CommonTransparent) < 0,
                    "Lower signed Material instance ID (-120) must sort before higher (250) even with later Sequence");

                var items = new List<FrameBuilder.DrawItem> { a, b };
                FrameBuilder.SortForCamera(items, OpaqueSortMode.NoDistanceSort);
                Assert.Same(rSecond, items[0].Renderer);
                Assert.Same(rFirst, items[1].Renderer);

                // 2. Shared material across sequentially instantiated runtime renderers: runtime
                //    Renderer instance IDs decrease (-2, -4, ...), so the later-instantiated
                //    renderer has a LOWER signed Renderer instance ID but a HIGHER Sequence.
                //    Matches Unity 6000.0.71f1: earlier Sequence draws first and later Sequence
                //    draws second (on top), NOT inverted by negative Renderer instance ID.
                Assert.True(rSecond.m_InstanceID < rFirst.m_InstanceID,
                    "Control: later-instantiated runtime renderer has a lower signed instance ID");
                var sharedEarly = new FrameBuilder.DrawItem
                {
                    Renderer = rFirst,
                    Material = matFirst,
                    Queue = 3000,
                    Distance = 12.5f,
                    Sequence = 10,
                };
                var sharedLate = new FrameBuilder.DrawItem
                {
                    Renderer = rSecond,
                    Material = matFirst,
                    Queue = 3000,
                    Distance = 12.5f,
                    Sequence = 20,
                };
                Assert.True(
                    FrameBuilder.CompareForList(in sharedEarly, in sharedLate, SortingCriteria.CommonTransparent) < 0,
                    "Shared-material equal-distance transparent ties must preserve Sequence ascending");

                var sharedItems = new List<FrameBuilder.DrawItem> { sharedLate, sharedEarly };
                FrameBuilder.SortForCamera(sharedItems, OpaqueSortMode.NoDistanceSort);
                Assert.Same(rFirst, sharedItems[0].Renderer);
                Assert.Same(rSecond, sharedItems[1].Renderer);
            }
            finally
            {
                matFirst.m_InstanceID = origMatFirstId;
                matSecond.m_InstanceID = origMatSecondId;
            }
        }

        [Fact]
        public void CanvasTransparentDrawsPreserveHierarchySequenceAcrossDistinctMaterials()
        {
            var shader = Shader.Find("UI/Default") ?? Shader.Create("Tests/CanvasTransparentOrder", 3000);
            var bgMat = Track(new Material(shader) { name = "CanvasBgHigherId" });
            var fgMat = Track(new Material(shader) { name = "CanvasFgLowerId" });

            int origBgId = bgMat.m_InstanceID;
            int origFgId = fgMat.m_InstanceID;
            try
            {
                // Foreground UI element (later Sequence) uses a material with a LOWER signed
                // instance ID than the background UI element (earlier Sequence). Within a
                // ScreenSpaceCamera / WorldSpace Canvas all draws share (SortingLayer, SortingOrder,
                // Queue, Distance) and must stay strictly in UI hierarchy Sequence order rather
                // than sorting foreground behind background by material instance ID.
                bgMat.m_InstanceID = 500;
                fgMat.m_InstanceID = -120;

                var bg = new FrameBuilder.DrawItem
                {
                    CanvasDraw = true,
                    Material = bgMat,
                    Queue = 3000,
                    SortingLayer = 0,
                    SortingOrder = 3,
                    Distance = 100f,
                    Sequence = 10,
                };
                var fg = new FrameBuilder.DrawItem
                {
                    CanvasDraw = true,
                    Material = fgMat,
                    Queue = 3000,
                    SortingLayer = 0,
                    SortingOrder = 3,
                    Distance = 100f,
                    Sequence = 11,
                };

                Assert.True(
                    FrameBuilder.CompareForList(in bg, in fg, SortingCriteria.CommonTransparent) < 0,
                    "CanvasDraw earlier Sequence must sort before later Sequence even when foreground material has lower instance ID");

                var camItems = new List<FrameBuilder.DrawItem> { fg, bg };
                FrameBuilder.SortForCamera(camItems, OpaqueSortMode.NoDistanceSort);
                Assert.Same(bgMat, camItems[0].Material);
                Assert.Same(fgMat, camItems[1].Material);

                var listItems = new List<FrameBuilder.DrawItem> { fg, bg };
                var order = new[] { 0, 1 };
                FrameBuilder.SortRendererList(listItems, order, SortingCriteria.CommonTransparent);
                Assert.Same(bgMat, listItems[order[0]].Material);
                Assert.Same(fgMat, listItems[order[1]].Material);

                // Control: non-Canvas transparent draws with the exact same materials still
                // tie-break by signed material instance ID ascending.
                var nonCanvasBg = bg;
                nonCanvasBg.CanvasDraw = false;
                var nonCanvasFg = fg;
                nonCanvasFg.CanvasDraw = false;
                Assert.True(
                    FrameBuilder.CompareForList(in nonCanvasFg, in nonCanvasBg, SortingCriteria.CommonTransparent) < 0,
                    "Control: non-Canvas transparent draws must still tie-break by signed material instance ID");
            }
            finally
            {
                bgMat.m_InstanceID = origBgId;
                fgMat.m_InstanceID = origFgId;
            }
        }

        [Fact]
        public void BuiltinForwardMixedNativeAndFallbackPreservesOrderAndTransparentQueueIsolation()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            GraphicsSettings.defaultRenderPipeline = null;
            try
            {
                var cam = MakeCamera();
                cam.transform.position = Vector3.zero;
                cam.transform.rotation = Quaternion.identity;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.allowMSAA = false;
                cam.allowHDR = false;

                var rt = Track(new RenderTexture(64, 64, 24));
                rt.Create();
                cam.targetTexture = rt;

                var mesh = MakeQuadMesh("BuiltinMixQuad");
                var fwdShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinMixFwd\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }"));
                var opqMatA = Track(new Material(fwdShader) { name = "OpqMatA", renderQueue = 2000 });
                var opqMatB = Track(new Material(fwdShader) { name = "OpqMatB", renderQueue = 2050 });
                var transMat = Track(new Material(fwdShader) { name = "TransMat", renderQueue = 3000 });

                // Native opaque MeshRenderer (queue 2000)
                var nativeMr = MakeMeshRenderer("NativeOpq", new Vector3(-1f, 0f, 5f), mesh, opqMatA);

                // Fallback opaque MeshRenderer via MaterialPropertyBlock (queue 2050 -> must sort after queue 2000)
                var mpbMr = MakeMeshRenderer("MpbOpq", new Vector3(1f, 0f, 5f), mesh, opqMatB);
                var mpb = new MaterialPropertyBlock();
                mpb.SetFloat("_TestProp", 1f);
                mpbMr.SetPropertyBlock(mpb);

                // SkinnedMeshRenderer (native skinned slot, queue 2000)
                var smrGo = Track(new GameObject("BuiltinSkinned"));
                smrGo.transform.position = new Vector3(0f, 1f, 5f);
                var smr = smrGo.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = mesh;
                smr.sharedMaterial = opqMatA;

                // Transparent ParticleSystemRenderer (queue 3000 -> must NOT appear in opaque pass and must draw in transparent pass)
                var psGo = Track(new GameObject("BuiltinParticles"));
                psGo.transform.position = new Vector3(0f, 0f, 6f);
                var ps = psGo.AddComponent<ParticleSystem>();
                var psr = psGo.GetComponent<ParticleSystemRenderer>();
                psr.sharedMaterial = transMat;
                ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startLifetime = 5f, startSize = 1f }, 1);

                ulong opqAHandle = opqMatA.Sync(profileDraw: false);
                ulong opqBHandle = opqMatB.Sync(profileDraw: false);
                ulong transHandle = transMat.Sync(profileDraw: false);

                List<(ulong Material, Matrix4x4 Model)> RenderBuiltinFrame()
                {
                    GfxStream.Flush();
                    GfxStream.BeginFrame(64, 64, ColorSpace.Gamma);
                    FrameBuilder.RenderCamera(cam, automatic: false);
                    var ops = ReadDrawOps(GfxStream.Recorded);
                    GfxStream.EndFrame();
                    FrameBuilder.EndFrameShadowSlotCache();
                    return ops;
                }

                // Run both cold-populate (frame 0) and warm-cached (frame 1) passes.
                for (int frame = 0; frame < 2; frame++)
                {
                    var ops = RenderBuiltinFrame();
                    Assert.Equal(4, ops.Count);
                    // Queue 2000 native + skinned before queue 2050 MPB fallback before queue 3000 transparent particles.
                    Assert.Equal(opqAHandle, ops[0].Material);
                    Assert.Equal(opqAHandle, ops[1].Material);
                    // MPB renderer uses a derived material handle distinct from base opqAHandle/opqBHandle/transHandle.
                    Assert.NotEqual(0UL, ops[2].Material);
                    Assert.NotEqual(opqAHandle, ops[2].Material);
                    Assert.NotEqual(transHandle, ops[2].Material);
                    Assert.Equal(1f, ops[2].Model.m03, 3);
                    Assert.Equal(transHandle, ops[3].Material);
                }

                // Control: disabling all renderers yields 0 draws across repeated frames without stale DrawTable keys.
                nativeMr.enabled = false;
                mpbMr.enabled = false;
                smr.enabled = false;
                psr.enabled = false;
                for (int frame = 0; frame < 2; frame++)
                {
                    var ops = RenderBuiltinFrame();
                    Assert.Empty(ops);
                }
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevRp;
            }
        }

        [Fact]
        public void BuiltinCameraDepthAndShadowCastersNativeExplicitPass()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            var prevShadows = QualitySettings.shadows;
            var prevCascades = QualitySettings.shadowCascades;
            var prevDist = QualitySettings.shadowDistance;
            GraphicsSettings.defaultRenderPipeline = null;
            QualitySettings.shadows = ShadowQuality.All;
            QualitySettings.shadowCascades = 2;
            QualitySettings.shadowDistance = 50f;
            try
            {
                var cam = MakeCamera();
                cam.transform.position = new Vector3(0f, 2f, -8f);
                cam.transform.LookAt(Vector3.zero);
                cam.depthTextureMode = DepthTextureMode.Depth;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.allowMSAA = false;
                cam.allowHDR = false;

                var rt = Track(new RenderTexture(64, 64, 24));
                rt.Create();
                cam.targetTexture = rt;

                var lightGo = Track(new GameObject("BuiltinShadowDirLight"));
                lightGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Hard;

                var mesh = MakeQuadMesh("BuiltinShadowQuad");
                var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinShadowExplicit\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } Pass { Tags { \"LightMode\"=\"ShadowCaster\" } } } }"));
                var mat = Track(new Material(shader) { name = "ShadowExplicitMat", renderQueue = 2000 });

                var mrOn = MakeMeshRenderer("CasterOn", new Vector3(-1f, 0f, 0f), mesh, mat);
                mrOn.shadowCastingMode = ShadowCastingMode.On;

                var mrShadowsOnly = MakeMeshRenderer("CasterShadowsOnly", new Vector3(1f, 0f, 0f), mesh, mat);
                mrShadowsOnly.shadowCastingMode = ShadowCastingMode.ShadowsOnly;

                var mrTwoSided = MakeMeshRenderer("CasterTwoSided", new Vector3(0f, 1f, 0f), mesh, mat);
                mrTwoSided.shadowCastingMode = ShadowCastingMode.TwoSided;

                var mrOff = MakeMeshRenderer("CasterOff", new Vector3(0f, -1f, 0f), mesh, mat);
                mrOff.shadowCastingMode = ShadowCastingMode.Off;

                int RenderAndCount()
                {
                    GfxStream.Flush();
                    GfxStream.BeginFrame(64, 64, ColorSpace.Gamma);
                    FrameBuilder.RenderCamera(cam, automatic: false);
                    var ops = ReadDrawOps(GfxStream.Recorded);
                    GfxStream.EndFrame();
                    FrameBuilder.EndFrameShadowSlotCache();
                    return ops.Count;
                }

                // Cold populate (frame 0) and warm cached native PassModeExplicit (frame 1) must emit identical draw counts.
                int coldCount = RenderAndCount();
                int warmCount = RenderAndCount();
                Assert.True(coldCount > 0);
                Assert.Equal(coldCount, warmCount);

                var casters = FrameBuilder.CollectedCastersForTests;
                Assert.Contains(casters, d => ReferenceEquals(d.Renderer, mrOn));
                Assert.Contains(casters, d => ReferenceEquals(d.Renderer, mrShadowsOnly));
                Assert.Contains(casters, d => ReferenceEquals(d.Renderer, mrTwoSided));
                Assert.DoesNotContain(casters, d => ReferenceEquals(d.Renderer, mrOff));

                // Control: disabling shadow casting on mrOn immediately drops its draws on the next frame.
                mrOn.shadowCastingMode = ShadowCastingMode.Off;
                int afterDisableCount = RenderAndCount();
                Assert.True(afterDisableCount < warmCount, $"Expected fewer draws after disabling shadow caster ({afterDisableCount} vs {warmCount})");
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, mrOn));
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevRp;
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowDistance = prevDist;
            }
        }

        [Fact]
        public void TransparentEqualDistanceTieBreakUsesSourceMaterialIdAcrossMaterialPropertyBlocks()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            GraphicsSettings.defaultRenderPipeline = null;
            try
            {
                var cam = MakeCamera();
                cam.transform.position = new Vector3(0f, 0f, -10f);
                cam.transform.rotation = Quaternion.identity;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.allowMSAA = false;
                cam.allowHDR = false;

                var rt = Track(new RenderTexture(32, 32, 24));
                rt.Create();
                cam.targetTexture = rt;

                var mesh = MakeQuadMesh("TieBreakQuad");
                var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestMpbTieBreak\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));

                // Asset material gets a positive instance ID; runtime material (`r.material`) gets a negative instance ID.
                Material assetMat;
                using (ObjectRegistry.AsAssets())
                    assetMat = Track(new Material(shader) { name = "TieBreakAssetMat", renderQueue = 3000 });
                Assert.True(assetMat.GetInstanceID() > 0, $"Expected positive asset material ID, got {assetMat.GetInstanceID()}");

                // Register the asset-material renderer FIRST and the runtime-instance renderer SECOND at the exact same position.
                // Without preserving source SortMaterialInstanceId on MPB copies, DrawnMaterial creates synthetic positive IDs in
                // registration order, reversing Unity's signed sharedMaterial.GetInstanceID() ascending tie-breaker!
                var assetMr = MakeMeshRenderer("AssetMpbFirst", new Vector3(0f, 0f, 5f), mesh, assetMat);
                var runtimeMr = MakeMeshRenderer("RuntimeMpbSecond", new Vector3(0f, 0f, 5f), mesh, assetMat);
                var runtimeMat = Track(runtimeMr.material); // instantiates negative runtime material
                Assert.True(runtimeMat.GetInstanceID() < 0, $"Expected negative runtime material ID, got {runtimeMat.GetInstanceID()}");

                // Attach distinct MaterialPropertyBlocks to both renderers.
                var mpbAsset = new MaterialPropertyBlock();
                mpbAsset.SetColor("_Color", Color.green);
                assetMr.SetPropertyBlock(mpbAsset);

                var mpbRuntime = new MaterialPropertyBlock();
                mpbRuntime.SetColor("_Color", Color.blue);
                runtimeMr.SetPropertyBlock(mpbRuntime);

                // Verify DrawnMaterial keeps distinct GPU state IDs while preserving underlying source SortMaterialInstanceId.
                var drawnAsset = assetMr.DrawnMaterial(0, assetMat);
                var drawnRuntime = runtimeMr.DrawnMaterial(0, runtimeMat);
                Assert.NotEqual(assetMat.GetInstanceID(), drawnAsset.GetInstanceID());
                Assert.NotEqual(runtimeMat.GetInstanceID(), drawnRuntime.GetInstanceID());
                Assert.Equal(assetMat.GetInstanceID(), drawnAsset.SortMaterialInstanceId);
                Assert.Equal(runtimeMat.GetInstanceID(), drawnRuntime.SortMaterialInstanceId);
                Assert.True(drawnRuntime.SortMaterialInstanceId < drawnAsset.SortMaterialInstanceId);

                // Verify canvas clip variant also preserves SortMaterialInstanceId.
                var clipVariant = runtimeMat.GetOrUpdateCanvasClipVariant("UNITY_UI_CLIP_RECT", true);
                Assert.Equal(runtimeMat.GetInstanceID(), clipVariant.SortMaterialInstanceId);

                ulong drawnAssetHandle = drawnAsset.Sync(profileDraw: false);
                ulong drawnRuntimeHandle = drawnRuntime.Sync(profileDraw: false);
                Assert.NotEqual(drawnAssetHandle, drawnRuntimeHandle);

                // 1. Built-in Forward path (fallback MPB sort keys + CompareTransparent):
                //    runtimeMat (negative ID) must draw FIRST, assetMat (positive ID) SECOND.
                for (int frame = 0; frame < 2; frame++)
                {
                    GfxStream.Flush();
                    GfxStream.BeginFrame(32, 32, ColorSpace.Gamma);
                    FrameBuilder.RenderCamera(cam, automatic: false);
                    var ops = ReadDrawOps(GfxStream.Recorded);
                    GfxStream.EndFrame();
                    FrameBuilder.EndFrameShadowSlotCache();

                    Assert.Equal(2, ops.Count);
                    Assert.Equal(drawnRuntimeHandle, ops[0].Material);
                    Assert.Equal(drawnAssetHandle, ops[1].Material);
                }

                // 2. SRP transparent sorting path (`SortingCriteria.CommonTransparent`):
                GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
                GraphicsSettings.useScriptableRenderPipelineBatching = false;
                {
                    var ctx = new ScriptableRenderContext();
                    Assert.True(cam.TryGetCullingParameters(out var cullParams));
                    var culling = ctx.Cull(ref cullParams);
                    var drawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
                    {
                        criteria = SortingCriteria.CommonTransparent,
                    })
                    {
                        enableInstancing = false,
                        perObjectData = PerObjectData.None,
                    };
                    var filtering = new FilteringSettings(RenderQueueRange.transparent);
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

                    Assert.Equal(2, ops.Count);
                    Assert.Equal(drawnRuntimeHandle, ops[0].Material);
                    Assert.Equal(drawnAssetHandle, ops[1].Material);
                }

                // 3. Control: swapping the source materials on the two renderers flips which renderer draws second.
                GraphicsSettings.defaultRenderPipeline = null;
                assetMr.sharedMaterial = runtimeMat;
                runtimeMr.sharedMaterial = assetMat;
                var swappedAssetMrHandle = assetMr.DrawnMaterial(0, runtimeMat).Sync(profileDraw: false);
                var swappedRuntimeMrHandle = runtimeMr.DrawnMaterial(0, assetMat).Sync(profileDraw: false);
                Assert.Equal(runtimeMat.GetInstanceID(), assetMr.DrawnMaterial(0, runtimeMat).SortMaterialInstanceId);
                Assert.Equal(assetMat.GetInstanceID(), runtimeMr.DrawnMaterial(0, assetMat).SortMaterialInstanceId);

                GfxStream.Flush();
                GfxStream.BeginFrame(32, 32, ColorSpace.Gamma);
                FrameBuilder.RenderCamera(cam, automatic: false);
                var swappedOps = ReadDrawOps(GfxStream.Recorded);
                GfxStream.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();

                Assert.Equal(2, swappedOps.Count);
                Assert.Equal(swappedAssetMrHandle, swappedOps[0].Material);
                Assert.Equal(swappedRuntimeMrHandle, swappedOps[1].Material);
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevRp;
            }
        }

        Mesh MakeSkinnedMesh(string name, bool singleTriangle = false)
        {
            var mesh = Track(new Mesh
            {
                name = name,
                vertices = singleTriangle
                    ? new[]
                    {
                        new Vector3(-0.5f, -0.5f, 0f),
                        new Vector3(0.5f, -0.5f, 0f),
                        new Vector3(0.5f, 0.5f, 0f),
                    }
                    : new[]
                    {
                        new Vector3(-0.5f, -0.5f, 0f),
                        new Vector3(0.5f, -0.5f, 0f),
                        new Vector3(0.5f, 0.5f, 0f),
                        new Vector3(-0.5f, 0.5f, 0f),
                    },
                triangles = singleTriangle ? new[] { 0, 1, 2 } : new[] { 0, 1, 2, 0, 2, 3 },
                boneWeights = singleTriangle
                    ? new[]
                    {
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    }
                    : new[]
                    {
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                        new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    },
                bindposes = new[] { Matrix4x4.identity },
            });
            mesh.RecalculateBounds();
            return mesh;
        }

        [Fact]
        public void SkinnedMeshRendererPersistsDirectEmitAcrossSkinPassesAndInvalidatesOnMutations()
        {
            Assert.True(RenderWorldNative.HasDrawTable, "libunbound_world DrawTable API should be loaded");
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = true;

            var cam = MakeCamera();
            var quadMesh = MakeSkinnedMesh("SkinnedQuad", singleTriangle: false);
            var triMesh = MakeSkinnedMesh("SkinnedTri", singleTriangle: true);
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestDrawTableSkinned\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "SkinnedMat", renderQueue = 2000 });

            SkinnedMeshRenderer MakeSkinned(string name, Vector3 pos, out Transform bone)
            {
                var go = Track(new GameObject(name));
                go.transform.position = pos;
                var boneGo = Track(new GameObject(name + "_Bone"));
                boneGo.transform.SetParent(go.transform, worldPositionStays: false);
                bone = boneGo.transform;
                var smr = go.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = quadMesh;
                smr.bones = new[] { bone };
                smr.rootBone = bone;
                smr.sharedMaterial = mat;
                return smr;
            }

            var smr1 = MakeSkinned("SMR1", new Vector3(-2f, 0f, 0f), out var bone1);
            var smr2 = MakeSkinned("SMR2", new Vector3(2f, 0f, 0f), out var bone2);

            (long Draws, long Tris, long DirectEmits, List<(ulong Material, Matrix4x4 Model)> Ops) RunSrpFrame()
            {
                Time.s_FrameCount++;
                SkinnedMeshRenderer.SkinningPass();
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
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
                long beforeDirect = FrameBuilder.s_NativeDirectEmitCount;
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                long directDelta = FrameBuilder.s_NativeDirectEmitCount - beforeDirect;
                var ops = ReadDrawOps(GfxStream.Recorded);
                RenderStats.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();
                return (RenderStats.LastDraws, RenderStats.LastTriangles, directDelta, ops);
            }

            // Frame 1 populates both SkinnedMeshRenderer slots into the native DrawTable.
            var f1 = RunSrpFrame();
            Assert.Equal(2, f1.Draws);
            Assert.Equal(4, f1.Tris);

            // Frame 2 & 3 advance SkinPass and animate bone transforms: DrawTable must stay on the
            // native EmittedDirect fast path without slot invalidation or fallback churn.
            bone1.localPosition = new Vector3(0.25f, 0f, 0f);
            bone2.localPosition = new Vector3(-0.25f, 0f, 0f);
            var f2 = RunSrpFrame();
            Assert.Equal(2, f2.Draws);
            Assert.Equal(4, f2.Tris);
            Assert.Equal(1, f2.DirectEmits);

            bone1.localPosition = new Vector3(0.5f, 0.2f, 0f);
            var f3 = RunSrpFrame();
            Assert.Equal(2, f3.Draws);
            Assert.Equal(4, f3.Tris);
            Assert.Equal(1, f3.DirectEmits);
            // Verify the deformed mesh was synced (not left dirty) on the direct-emit pass.
            Assert.True(smr1.TryGetCurrentPassSkinnedMesh(out var skinned1, out _));
            Assert.False(skinned1.m_Dirty);

            // Control A: swapping sharedMesh to a 1-triangle mesh invalidates the slot and updates triangle count.
            smr1.sharedMesh = triMesh;
            var fMeshSwap = RunSrpFrame();
            Assert.Equal(2, fMeshSwap.Draws);
            Assert.Equal(3, fMeshSwap.Tris);
            // Subsequent SkinPass with the new mesh returns immediately to EmittedDirect.
            var fMeshSwapSteady = RunSrpFrame();
            Assert.Equal(2, fMeshSwapSteady.Draws);
            Assert.Equal(3, fMeshSwapSteady.Tris);
            Assert.Equal(1, fMeshSwapSteady.DirectEmits);

            // Control B: changing rootBone invalidates the slot and reflects the new root position in the draw matrix.
            var altRootGo = Track(new GameObject("AltRoot"));
            altRootGo.transform.position = new Vector3(7f, 1f, 0f);
            smr1.rootBone = altRootGo.transform;
            var fRootSwap = RunSrpFrame();
            Assert.Equal(2, fRootSwap.Draws);
            Assert.Contains(fRootSwap.Ops, op => Mathf.Abs(op.Model.m03 - 7f) < 1e-3f && Mathf.Abs(op.Model.m13 - 1f) < 1e-3f);

            // Control C: single visible SkinnedMeshRenderer (after destroying smr2) also stays on EmittedDirect.
            Object.DestroyImmediate(smr2.gameObject);
            var fSinglePop = RunSrpFrame();
            Assert.Equal(1, fSinglePop.Draws);
            Assert.Equal(1, fSinglePop.Tris);
            bone1.localPosition = new Vector3(0.75f, 0f, 0f);
            var fSingleSteady = RunSrpFrame();
            Assert.Equal(1, fSingleSteady.Draws);
            Assert.Equal(1, fSingleSteady.Tris);
            Assert.Equal(1, fSingleSteady.DirectEmits);

            // Control D: mutating smr1.bones within the SAME SkinPass invalidates renderer meta
            // immediately (toggling IsSkinned off removes the skinned draw slot on the same pass).
            smr1.bones = Array.Empty<Transform>();
            var ctxSamePass = new ScriptableRenderContext();
            Assert.True(cam.TryGetCullingParameters(out var samePassCull));
            var samePassCulling = ctxSamePass.Cull(ref samePassCull);
            var samePassDrawing = new DrawingSettings(new ShaderTagId("UniversalForward"), new SortingSettings(cam)
            {
                criteria = SortingCriteria.CommonOpaque,
            })
            {
                enableInstancing = false,
                perObjectData = PerObjectData.None,
            };
            var samePassFilter = new FilteringSettings(RenderQueueRange.opaque);
            var samePassRlp = new RendererListParams(samePassCulling, samePassDrawing, samePassFilter);
            var samePassRl = ctxSamePass.CreateRendererList(ref samePassRlp);
            var samePassCb = new CommandBuffer();
            samePassCb.DrawRendererList(samePassRl);
            GfxStream.Flush();
            long beforeSamePassDirect = FrameBuilder.s_NativeDirectEmitCount;
            ctxSamePass.ExecuteCommandBuffer(samePassCb);
            ctxSamePass.Submit();
            samePassCb.Dispose();
            FrameBuilder.EndFrameShadowSlotCache();
            Assert.Equal(0L, FrameBuilder.s_NativeDirectEmitCount - beforeSamePassDirect);
        }

        [Fact]
        public void BuiltinSkinnedSlotFallbackRemovesStaleCachedSkinnedSlotAndRecoversCleanly()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.ResetForTests();
            try
            {
                ShaderPassInfo.s_CallForTests = name => JsonSerializer.Serialize(new
                {
                    shader = name,
                    found = true,
                    tags = new Dictionary<string, string>(),
                    dependencies = new Dictionary<string, string>(),
                    passes = new[]
                    {
                        new { name = "ForwardBase", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                    },
                });
                GraphicsSettings.defaultRenderPipeline = null;

                var cam = MakeCamera();
                cam.enabled = false;
                cam.allowHDR = false;
                cam.allowMSAA = false;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.targetTexture = Track(new RenderTexture(16, 16, 16));

                var quadMesh = MakeSkinnedMesh("BuiltinSkinnedQuad", singleTriangle: false);
                var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestBuiltinSkinnedFallback\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }"));
                var mat = Track(new Material(shader) { name = "BuiltinSkinnedMat", renderQueue = 2000 });

                var go = Track(new GameObject("BuiltinSMR"));
                var boneGo = Track(new GameObject("BuiltinSMR_Bone"));
                boneGo.transform.SetParent(go.transform, worldPositionStays: false);
                var smr = go.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = quadMesh;
                smr.bones = new[] { boneGo.transform };
                smr.rootBone = boneGo.transform;
                smr.sharedMaterial = mat;

                (int MatDraws, long DirectEmits) RunBuiltinFrame()
                {
                    Time.s_FrameCount++;
                    SkinnedMeshRenderer.SkinningPass();
                    GfxStream.Flush();
                    long beforeDirect = FrameBuilder.s_NativeDirectEmitCount;
                    cam.Render();
                    long directDelta = FrameBuilder.s_NativeDirectEmitCount - beforeDirect;
                    int matDraws = ReadDrawOps(GfxStream.Recorded).Count;
                    FrameBuilder.EndFrameShadowSlotCache();
                    return (matDraws, directDelta);
                }

                // Populate Built-in draw table with the cached SMR slot and verify steady direct emit.
                var f1 = RunBuiltinFrame();
                Assert.Equal(1, f1.MatDraws);
                var f2 = RunBuiltinFrame();
                Assert.Equal(1, f2.MatDraws);
                Assert.True(f2.DirectEmits >= 1);

                // Transition SMR to fallback (MaterialPropertyBlock forces Built-in fallback path) and
                // advance SkinPass: stale CachedSkinnedSlot must be removed cleanly with no churn/crash.
                var mpb = new MaterialPropertyBlock();
                mpb.SetFloat("_Test", 1f);
                smr.SetPropertyBlock(mpb);
                var fFallback1 = RunBuiltinFrame();
                Assert.Equal(1, fFallback1.MatDraws);
                var fFallback2 = RunBuiltinFrame();
                Assert.Equal(1, fFallback2.MatDraws);

                // Clear property block and verify SMR returns cleanly to native direct emit.
                smr.SetPropertyBlock(null);
                var fRecoverPop = RunBuiltinFrame();
                Assert.Equal(1, fRecoverPop.MatDraws);
                var fRecoverDirect = RunBuiltinFrame();
                Assert.Equal(1, fRecoverDirect.MatDraws);
                Assert.True(fRecoverDirect.DirectEmits >= 1);
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
            }
        }

        [Fact]
        public void EndFrameShadowSlotCacheReleasesDestroyedSkinnedSlotReferences()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.ResetForTests();
            try
            {
                ShaderPassInfo.s_CallForTests = name => JsonSerializer.Serialize(new
                {
                    shader = name,
                    found = true,
                    tags = new Dictionary<string, string>(),
                    dependencies = new Dictionary<string, string>(),
                    passes = new[]
                    {
                        new { name = "ForwardBase", tags = new Dictionary<string, string> { ["LightMode"] = "ForwardBase" } },
                    },
                });
                GraphicsSettings.defaultRenderPipeline = null;

                var cam = MakeCamera();
                cam.enabled = false;
                cam.allowHDR = false;
                cam.allowMSAA = false;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.targetTexture = Track(new RenderTexture(16, 16, 16));

                var quadMesh = MakeSkinnedMesh("ReleaseSkinnedQuad", singleTriangle: false);
                var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                    "Shader \"Unbound/TestReleaseSkinned\" { SubShader { Pass { Tags { \"LightMode\"=\"ForwardBase\" } } } }"));
                var mat = Track(new Material(shader) { name = "ReleaseSkinnedMat", renderQueue = 2000 });

                var (weakSmr, weakRoot) = PopulateAndDestroySkinnedRenderer(cam, quadMesh, mat);

                // EndFrameShadowSlotCache must evict any cached table whose SkinnedSlots reference
                // a destroyed SkinnedMeshRenderer, Mesh, or SkinRoot so unloaded scene hierarchies
                // are not retained across frames.
                FrameBuilder.EndFrameShadowSlotCache();

                for (int i = 0; i < 6 && (weakSmr.IsAlive || weakRoot.IsAlive); i++)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    GC.Collect();
                }
                Assert.False(weakSmr.IsAlive, "Destroyed SkinnedMeshRenderer remained strongly referenced in native draw table cache");
                Assert.False(weakRoot.IsAlive, "Destroyed SkinRoot Transform remained strongly referenced in native draw table cache");
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
            }
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static (WeakReference WeakSmr, WeakReference WeakRoot) PopulateAndDestroySkinnedRenderer(
            Camera cam, Mesh quadMesh, Material mat)
        {
            var go = new GameObject("TransientSMR");
            var boneGo = new GameObject("TransientSMR_Bone");
            boneGo.transform.SetParent(go.transform, worldPositionStays: false);
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = quadMesh;
            smr.bones = new[] { boneGo.transform };
            smr.rootBone = boneGo.transform;
            smr.sharedMaterial = mat;

            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinningPass();
            GfxStream.Flush();
            cam.Render();
            FrameBuilder.EndFrameShadowSlotCache();

            var weakSmr = new WeakReference(smr);
            var weakRoot = new WeakReference(boneGo.transform);

            Object.DestroyImmediate(go);
            return (weakSmr, weakRoot);
        }

        [Fact]
        public void UnrelatedMeshAndRendererEditsKeepDrawTableReusable_TrackedEditsUpdate()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = true;

            var cam = MakeCamera();
            var meshA = MakeQuadMesh("TrackedMeshA");
            var meshB = MakeQuadMesh("TrackedMeshB");
            var unrelatedMesh = MakeQuadMesh("UnrelatedMesh");
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestDrawTableMeshIso\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var matA = Track(new Material(shader) { name = "IsoMatA", renderQueue = 2000, enableInstancing = false });
            var matB = Track(new Material(shader) { name = "IsoMatB", renderQueue = 2000, enableInstancing = false });

            var r1 = MakeMeshRenderer("IsoR1", new Vector3(-2f, 0f, 0f), meshA, matA);
            var r2 = MakeMeshRenderer("IsoR2", new Vector3(2f, 0f, 0f), meshB, matB);

            // Attach unrelatedMesh to a disabled renderer so Mesh.m_UsedByMeshFilter is true and
            // editing it bumps Mesh.s_AnyVersion, while remaining outside the visible draw table.
            var disabledR = MakeMeshRenderer("IsoDisabled", new Vector3(0f, 5f, 0f), unrelatedMesh, matA);
            disabledR.enabled = false;

            (long Draws, long Tris, long Rebuilds, long SlotInvs, long Directs) RunPass()
            {
                long r0 = FrameBuilder.s_NativeDrawTableRebuildCount;
                long i0 = FrameBuilder.s_NativeDrawTableSlotInvalidations;
                long d0 = FrameBuilder.s_NativeDirectEmitCount;
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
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
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                RenderStats.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();
                return (
                    RenderStats.LastDraws,
                    RenderStats.LastTriangles,
                    FrameBuilder.s_NativeDrawTableRebuildCount - r0,
                    FrameBuilder.s_NativeDrawTableSlotInvalidations - i0,
                    FrameBuilder.s_NativeDirectEmitCount - d0);
            }

            // Frame 1 populates; Frame 2 hits cached direct emit.
            var f1 = RunPass();
            Assert.Equal(2, f1.Draws);
            Assert.Equal(4, f1.Tris);
            var f2 = RunPass();
            Assert.Equal(2, f2.Draws);
            Assert.Equal(0, f2.Rebuilds);
            Assert.Equal(0, f2.SlotInvs);
            Assert.Equal(1, f2.Directs);

            // Editing an unrelated Mesh (bumps Mesh.s_AnyVersion) must NOT rebuild or invalidate the table.
            int meshVerBefore = Mesh.s_AnyVersion;
            unrelatedMesh.vertices = new[]
            {
                new Vector3(-1f, -1f, 0f),
                new Vector3(1f, -1f, 0f),
                new Vector3(1f, 1f, 0f),
                new Vector3(-1f, 1f, 0f),
            };
            unrelatedMesh.triangles = new[] { 0, 1, 2 };
            Assert.True(Mesh.s_AnyVersion > meshVerBefore);
            var fUnrelatedMesh = RunPass();
            Assert.Equal(2, fUnrelatedMesh.Draws);
            Assert.Equal(4, fUnrelatedMesh.Tris);
            Assert.Equal(0, fUnrelatedMesh.Rebuilds);
            Assert.Equal(0, fUnrelatedMesh.SlotInvs);
            Assert.Equal(1, fUnrelatedMesh.Directs);

            // Mutating an unregistered/disabled Renderer (bumps Renderer.s_AnyStateVersion) must NOT wipe the table.
            int renVerBefore = Renderer.s_AnyStateVersion;
            disabledR.renderingLayerMask = 8u;
            disabledR.shadowCastingMode = ShadowCastingMode.Off;
            Assert.True(Renderer.s_AnyStateVersion > renVerBefore);
            var fUnrelatedRen = RunPass();
            Assert.Equal(2, fUnrelatedRen.Draws);
            Assert.Equal(0, fUnrelatedRen.Rebuilds);
            Assert.Equal(0, fUnrelatedRen.SlotInvs);
            Assert.Equal(1, fUnrelatedRen.Directs);

            // Control 1: vertex-only edit on a tracked Mesh syncs in-place with zero rebuild and zero slot invalidation.
            meshA.vertices = new[]
            {
                new Vector3(-0.75f, -0.5f, 0f),
                new Vector3(0.75f, -0.5f, 0f),
                new Vector3(0.75f, 0.5f, 0f),
                new Vector3(-0.75f, 0.5f, 0f),
            };
            Assert.True(meshA.m_Dirty);
            var fVertexEdit = RunPass();
            Assert.Equal(2, fVertexEdit.Draws);
            Assert.Equal(4, fVertexEdit.Tris);
            Assert.Equal(0, fVertexEdit.Rebuilds);
            Assert.Equal(0, fVertexEdit.SlotInvs);
            Assert.Equal(1, fVertexEdit.Directs);
            Assert.False(meshA.m_Dirty, "Tracked mesh vertex edit must be synced in-place before direct emit");

            // Control 2: topology/index-count edit on a tracked Mesh invalidates ONLY its slot (no full rebuild)
            // and updates the emitted triangle count accurately.
            meshA.triangles = new[] { 0, 1, 2 };
            var fTopoEdit = RunPass();
            Assert.Equal(2, fTopoEdit.Draws);
            Assert.Equal(3, fTopoEdit.Tris);
            Assert.Equal(0, fTopoEdit.Rebuilds);
            Assert.Equal(1, fTopoEdit.SlotInvs);

            // Next steady-state frame returns to cached direct emit with zero invalidations.
            var fSteady = RunPass();
            Assert.Equal(2, fSteady.Draws);
            Assert.Equal(3, fSteady.Tris);
            Assert.Equal(0, fSteady.Rebuilds);
            Assert.Equal(0, fSteady.SlotInvs);
            Assert.Equal(1, fSteady.Directs);

            // Control 3: mutating a tracked Renderer in the table updates immediately without full table rebuild.
            r2.shadowCastingMode = ShadowCastingMode.ShadowsOnly;
            var fTrackedRen = RunPass();
            Assert.Equal(1, fTrackedRen.Draws);
            Assert.Equal(1, fTrackedRen.Tris);
            Assert.Equal(0, fTrackedRen.Rebuilds);
        }

        [Fact]
        public void ActiveWorldSpaceCanvasPreservesDirectEmitForOpaqueAndNonMatchingPasses_TransparentControlDraws()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            var basePassMock = ShaderPassInfo.s_CallForTests;
            // UI/Canvas shaders only have UniversalForward (no ShadowCaster / DepthOnly pass).
            ShaderPassInfo.s_CallForTests = name =>
                name == "Unbound/TestUiCanvasCoexist"
                    ? JsonSerializer.Serialize(new
                    {
                        shader = name,
                        found = true,
                        tags = new Dictionary<string, string>(),
                        dependencies = new Dictionary<string, string>(),
                        passes = new[]
                        {
                            new { name = "UniversalForward", tags = new Dictionary<string, string> { ["LightMode"] = "UniversalForward" } },
                        },
                    })
                    : basePassMock(name);
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = true;
            FrameBuilder.Sources.Add(CanvasSystem.Instance);

            var cam = MakeCamera();
            var mesh = MakeQuadMesh("CanvasCoexistQuad");
            var opaqueShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestOpaqueCanvasCoexist\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } Pass { Tags { \"LightMode\"=\"ShadowCaster\" } } } }"));
            var uiShader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestUiCanvasCoexist\" { SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));

            var opaqueMat = Track(new Material(opaqueShader) { name = "CoexistOpaque", renderQueue = 2000 });
            var transpMat = Track(new Material(uiShader) { name = "CoexistTransp3D", renderQueue = 3000 });
            var uiMat = Track(new Material(uiShader) { name = "CoexistCanvasUI", renderQueue = 3000 });

            MakeMeshRenderer("CoexistOpaque3D", new Vector3(-2f, 0f, 0f), mesh, opaqueMat);
            MakeMeshRenderer("CoexistTransp3D", new Vector3(2f, 0f, 0f), mesh, transpMat);

            // Active WorldSpace Canvas (Queue 3000) in front of the camera.
            var wsGo = Track(new GameObject("CoexistWorldCanvas", typeof(RectTransform)));
            wsGo.transform.position = new Vector3(0f, 0f, -5f);
            var wsCanvas = wsGo.AddComponent<Canvas>();
            wsCanvas.renderMode = RenderMode.WorldSpace;
            var uiItemGo = Track(new GameObject("CoexistUiQuad", typeof(RectTransform), typeof(CanvasRenderer)));
            uiItemGo.transform.SetParent(wsGo.transform, false);
            var cr = uiItemGo.GetComponent<CanvasRenderer>();
            cr.SetMesh(mesh);
            cr.materialCount = 1;
            cr.SetMaterial(uiMat, 0);

            // Active ScreenSpace-Camera Canvas (Queue 3000) bound to this camera.
            var camCanvasGo = Track(new GameObject("CoexistCamCanvas", typeof(RectTransform)));
            var camCanvas = camCanvasGo.AddComponent<Canvas>();
            camCanvas.renderMode = RenderMode.ScreenSpaceCamera;
            camCanvas.worldCamera = cam;
            var camUiGo = Track(new GameObject("CoexistCamUiQuad", typeof(RectTransform), typeof(CanvasRenderer)));
            camUiGo.transform.SetParent(camCanvasGo.transform, false);
            var camCr = camUiGo.GetComponent<CanvasRenderer>();
            camCr.SetMesh(mesh);
            camCr.materialCount = 1;
            camCr.SetMaterial(uiMat, 0);

            (long Draws, long Directs) DrawRange(string passTag, RenderQueueRange range, SortingCriteria criteria)
            {
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                long d0 = FrameBuilder.s_NativeDirectEmitCount;
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
                var drawing = new DrawingSettings(new ShaderTagId(passTag), new SortingSettings(cam)
                {
                    criteria = criteria,
                })
                {
                    enableInstancing = false,
                    perObjectData = PerObjectData.None,
                };
                var filtering = new FilteringSettings(range);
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
                return (RenderStats.LastDraws, FrameBuilder.s_NativeDirectEmitCount - d0);
            }

            // Warm up opaque draw table, then invalidate CanvasSystem.s_VisualVersion (as overlay HUD updates do)
            // and verify Opaque pass STILL takes the native direct-emit fast path (canDirectEmit = true).
            DrawRange("UniversalForward", RenderQueueRange.opaque, SortingCriteria.CommonOpaque);
            CanvasSystem.s_VisualVersion++;
            var opaquePass = DrawRange("UniversalForward", RenderQueueRange.opaque, SortingCriteria.CommonOpaque);
            Assert.Equal(1, opaquePass.Draws);
            Assert.Equal(1, opaquePass.Directs);

            // ShadowCaster pass (even with RenderQueueRange.all) must also stay direct-emit because
            // the canvas shader has no ShadowCaster pass and is filtered out before disabling canDirectEmit.
            DrawRange("ShadowCaster", RenderQueueRange.all, SortingCriteria.CommonOpaque);
            CanvasSystem.s_VisualVersion++;
            var shadowPass = DrawRange("ShadowCaster", RenderQueueRange.all, SortingCriteria.CommonOpaque);
            Assert.Equal(1, shadowPass.Draws);
            Assert.Equal(1, shadowPass.Directs);

            // Control: Transparent pass (2501..5000, UniversalForward) DOES overlap both canvases,
            // so the 3D transparent renderer + both camera canvases all draw cleanly together.
            CanvasSystem.s_VisualVersion++;
            var transpPass = DrawRange("UniversalForward", RenderQueueRange.transparent, SortingCriteria.CommonTransparent);
            Assert.Equal(3, transpPass.Draws);
            Assert.Equal(0, transpPass.Directs);
        }

        [Fact]
        public void SharedMeshVertexEditStillInvalidatesSkinnedSlot_AndMeshTrackingStaysBounded()
        {
            Assert.True(RenderWorldNative.HasDrawTable);
            using var mock = MockStandardPasses();
            GraphicsSettings.defaultRenderPipeline = Track(new DummyPipelineAsset());
            GraphicsSettings.useScriptableRenderPipelineBatching = true;

            var cam = MakeCamera();
            var sharedMesh = MakeSkinnedMesh("SharedMrSmrQuad", singleTriangle: false);
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Unbound/TestSharedMeshSmr\" { SubShader { Pass { Tags { \"LightMode\"=\"UniversalForward\" } } } }"));
            var mat = Track(new Material(shader) { name = "SharedMeshMat", renderQueue = 2000, enableInstancing = false });

            var mrGo = Track(new GameObject("SharedMR"));
            mrGo.transform.position = new Vector3(-2f, 0f, 0f);
            var mf = mrGo.AddComponent<MeshFilter>();
            mf.sharedMesh = sharedMesh;
            var mr = mrGo.AddComponent<MeshRenderer>();
            mr.sharedMaterial = mat;

            var smrGo = Track(new GameObject("SharedSMR"));
            smrGo.transform.position = new Vector3(2f, 0f, 0f);
            var boneGo = Track(new GameObject("SharedSMR_Bone"));
            boneGo.transform.SetParent(smrGo.transform, worldPositionStays: false);
            var smr = smrGo.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = sharedMesh;
            smr.bones = new[] { boneGo.transform };
            smr.rootBone = boneGo.transform;
            smr.sharedMaterial = mat;

            (long Draws, long SlotInvs) RunSrpPass()
            {
                long i0 = FrameBuilder.s_NativeDrawTableSlotInvalidations;
                var ctx = new ScriptableRenderContext();
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var culling = ctx.Cull(ref cullParams);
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
                RenderStats.EndFrame();
                ctx.ExecuteCommandBuffer(cb);
                ctx.Submit();
                cb.Dispose();
                RenderStats.EndFrame();
                FrameBuilder.EndFrameShadowSlotCache();
                return (RenderStats.LastDraws, FrameBuilder.s_NativeDrawTableSlotInvalidations - i0);
            }

            // Populate both MeshRenderer and SkinnedMeshRenderer in the same draw table.
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinningPass();
            var f1 = RunSrpPass();
            Assert.Equal(2, f1.Draws);

            // Mutate vertices of sharedMesh WITHIN THE SAME SkinPass: the MeshRenderer path syncs
            // sharedMesh in-place (clearing m_Dirty), yet the SkinnedMeshRenderer slot must STILL
            // detect SourceContentVersion mismatch and invalidate.
            sharedMesh.vertices = new[]
            {
                new Vector3(-1f, -0.5f, 0f),
                new Vector3(1f, -0.5f, 0f),
                new Vector3(1f, 0.5f, 0f),
                new Vector3(-1f, 0.5f, 0f),
            };
            var fSharedEdit = RunSrpPass();
            Assert.Equal(2, fSharedEdit.Draws);
            Assert.True(fSharedEdit.SlotInvs >= 1,
                "Editing a mesh shared by MeshRenderer and SkinnedMeshRenderer must still invalidate the cached SMR slot");

            // Toggle sharedMesh null/non-null and cycle destroyed procedural meshes across many frames:
            // TrackedMeshSlotCount and MeshCount must stay bounded (O(1) swap-remove & free-list reuse).
            for (int iter = 0; iter < 30; iter++)
            {
                var transient = new Mesh
                {
                    name = "Transient_" + iter,
                    vertices = new[]
                    {
                        new Vector3(-0.5f, -0.5f, 0f),
                        new Vector3(0.5f, -0.5f, 0f),
                        new Vector3(0.5f, 0.5f, 0f),
                    },
                    triangles = new[] { 0, 1, 2 },
                };
                transient.RecalculateBounds();
                mf.sharedMesh = transient;
                RunSrpPass();
                mf.sharedMesh = null;
                RunSrpPass();
                Object.DestroyImmediate(transient);
                RunSrpPass();
            }
            var (maxSlots, maxMeshes) = FrameBuilder.GetNativeDrawTableMeshTrackingStats();
            Assert.True(maxSlots <= 4, $"TrackedMeshSlotCount grew unbounded: {maxSlots}");
            Assert.True(maxMeshes <= 4, $"DrawTable MeshCount grew unbounded after destroying transient meshes: {maxMeshes}");
        }
    }
}
