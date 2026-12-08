using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class RenderParamsTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();
        readonly List<GraphicsBuffer> m_Buffers = new List<GraphicsBuffer>();

        public void Dispose()
        {
            Immediate.Queued.Clear();
            foreach (var b in m_Buffers) b?.Dispose();
            m_Buffers.Clear();
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        Mesh MakeQuad()
        {
            var mesh = new Mesh { name = "Quad" };
            m_Objects.Add(mesh);
            mesh.vertices = new[]
            {
                new Vector3(-1f, -1f, 0f), new Vector3(-1f, 1f, 0f),
                new Vector3(1f, 1f, 0f), new Vector3(1f, -1f, 0f),
            };
            mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            mesh.RecalculateBounds();
            return mesh;
        }

        Material MakeMaterial(bool instancing = false)
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/RenderParams\" { SubShader { Pass {} } }");
            m_Objects.Add(shader);
            var mat = new Material(shader) { enableInstancing = instancing };
            m_Objects.Add(mat);
            return mat;
        }

        [Fact]
        public void AllRenderMethodsPropagateRenderingLayerPriorityMotionModeAndPrevMatrix()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Immediate.Queued.Clear();

            var mesh = MakeQuad();
            var mat = MakeMaterial(instancing: true);
            var idxBuf = new GraphicsBuffer(GraphicsBuffer.Target.Index, 6, sizeof(uint));
            m_Buffers.Add(idxBuf);
            var argsNonIdx = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawArgs.size);
            m_Buffers.Add(argsNonIdx);
            var argsIdx = new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size);
            m_Buffers.Add(argsIdx);

            var cur = Matrix4x4.Translate(new Vector3(1.5f, 0f, 5f));
            var prev = Matrix4x4.Translate(new Vector3(3.25f, 0f, 5f));

            var rp = new RenderParams(mat)
            {
                renderingLayerMask = (1u << 2) | (1u << 5),
                rendererPriority = -7,
                motionVectorMode = MotionVectorGenerationMode.Object,
            };

            Graphics.RenderMesh(rp, mesh, 0, cur, prev);
            Assert.Single(Immediate.Queued);
            var q0 = Immediate.Queued[0];
            Assert.Equal((1u << 2) | (1u << 5), q0.RenderingLayerMask);
            Assert.Equal(-7, q0.RendererPriority);
            Assert.Equal(MotionVectorGenerationMode.Object, q0.MotionVectorMode);
            Assert.Equal(prev, q0.PrevObjectToWorld);
            Immediate.Queued.Clear();

            rp.rendererPriority = 13;
            rp.motionVectorMode = MotionVectorGenerationMode.ForceNoMotion;
            Graphics.RenderMeshInstanced(rp, mesh, 0, new[] { cur, prev });
            Assert.Equal(2, Immediate.Queued.Count);
            foreach (var q in Immediate.Queued)
            {
                Assert.Equal((1u << 2) | (1u << 5), q.RenderingLayerMask);
                Assert.Equal(13, q.RendererPriority);
                Assert.Equal(MotionVectorGenerationMode.ForceNoMotion, q.MotionVectorMode);
                Assert.Null(q.PrevObjectToWorld);
            }
            Immediate.Queued.Clear();

            Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 6, 1);
            Graphics.RenderMeshPrimitives(rp, mesh, 0, 1);
            Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, argsNonIdx, 1, 0);
            Graphics.RenderMeshIndirect(rp, mesh, argsIdx, 1, 0);
            Graphics.RenderPrimitivesIndexed(rp, MeshTopology.Triangles, idxBuf, 6, 0, 1);
            Graphics.RenderPrimitivesIndexedIndirect(rp, MeshTopology.Triangles, idxBuf, argsIdx, 1, 0);
            Assert.Equal(6, Immediate.Queued.Count);
            foreach (var q in Immediate.Queued)
            {
                Assert.Equal((1u << 2) | (1u << 5), q.RenderingLayerMask);
                Assert.Equal(13, q.RendererPriority);
                Assert.Equal(MotionVectorGenerationMode.ForceNoMotion, q.MotionVectorMode);
                Assert.Null(q.PrevObjectToWorld);
            }
        }

        [Fact]
        public void CompareForListSortsQueuedDrawsByRendererPriorityAndMixesWithSceneRenderers()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("Scene");
            m_Objects.Add(go);
            var mr = go.AddComponent<MeshRenderer>();
            mr.rendererPriority = 0;

            var low = new FrameBuilder.DrawItem { RendererPriority = -5, Sequence = 1 };
            var high = new FrameBuilder.DrawItem { RendererPriority = 5, Sequence = 2 };
            var scene = new FrameBuilder.DrawItem { Renderer = mr, Sequence = 3 };

            Assert.True(FrameBuilder.CompareForList(low, high, SortingCriteria.RendererPriority) < 0);
            Assert.True(FrameBuilder.CompareForList(high, low, SortingCriteria.RendererPriority) > 0);
            Assert.True(FrameBuilder.CompareForList(low, scene, SortingCriteria.RendererPriority) < 0);
            Assert.True(FrameBuilder.CompareForList(high, scene, SortingCriteria.RendererPriority) > 0);

            // Without SortingCriteria.RendererPriority, submission sequence wins.
            Assert.True(FrameBuilder.CompareForList(high, low, SortingCriteria.RenderQueue) > 0);
            Assert.True(FrameBuilder.CompareForList(low, high, SortingCriteria.RenderQueue) < 0);
        }

        [Fact]
        public void ObjectMotionMatchesMeasuredSrpAndBuiltinRulesForQueuedDraws()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var cur = Matrix4x4.Translate(new Vector3(1.5f, 0f, 5f));
            var prev = Matrix4x4.Translate(new Vector3(3.25f, 0f, 5f));

            // Camera mode: no object motion.
            var camItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Camera };
            Assert.False(FrameBuilder.ObjectMotion(camItem, out _, out _, out _));

            // Object with distinct prevObjectToWorld: moving = true, previous = prev.
            var movedItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = prev };
            Assert.True(FrameBuilder.ObjectMotion(movedItem, out var pOut, out bool mOut, out bool fOut));
            Assert.Equal(prev, pOut);
            Assert.True(mOut);
            Assert.False(fOut);

            // Object with identical prevObjectToWorld: moving = false, previous = cur.
            var sameItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = cur };
            Assert.True(FrameBuilder.ObjectMotion(sameItem, out pOut, out mOut, out fOut));
            Assert.Equal(cur, pOut);
            Assert.False(mOut);
            Assert.False(fOut);

            // Object with prevObjectToWorld == null: uses identity with moving = true (both SRP and Built-in RP).
            var noPrevItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = null };
            Assert.True(FrameBuilder.ObjectMotion(noPrevItem, out pOut, out mOut, out fOut));
            Assert.Equal(Matrix4x4.identity, pOut);
            Assert.True(mOut);
            Assert.False(fOut);

            // Object with prevObjectToWorld == null at identity Model: still reports moving = true.
            var identityNoPrevItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = Matrix4x4.identity, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = null };
            Assert.True(FrameBuilder.ObjectMotion(identityNoPrevItem, out pOut, out mOut, out fOut));
            Assert.Equal(Matrix4x4.identity, pOut);
            Assert.True(mOut);
            Assert.False(fOut);

            // RenderMeshInstanced (MeshInstanceCount > 0): returns false in both SRP and Built-in RP.
            var instItem = new FrameBuilder.DrawItem
            {
                Lighting = ImmediateLighting.Default,
                Model = cur,
                Setup = new DrawSetup { Instances = 1, MeshInstance = 0, MeshInstanceCount = 1 },
                MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion,
            };
            Assert.False(FrameBuilder.ObjectMotion(instItem, out _, out _, out _));

            // ForceNoMotion: forceNoMotion = true, moving = true, previous = identity.
            var forceItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };
            Assert.True(FrameBuilder.ObjectMotion(forceItem, out pOut, out mOut, out fOut));
            Assert.Equal(Matrix4x4.identity, pOut);
            Assert.True(mOut);
            Assert.True(fOut);
        }

        struct CustomInstancedData
        {
            public Matrix4x4 objectToWorld;
            public Matrix4x4 prevObjectToWorld;
        }

        sealed class DummyPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => new DummyPipeline();
            sealed class DummyPipeline : RenderPipeline
            {
                protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
            }
        }

        [Fact]
        public void BuiltinRenderingLayerDefaultsZeroAcrossDrawsAfterSrpSwitchAndCustomInstancedMotionWarns()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            // Built-in RP (srp: false) on measured releases does not inject per-renderer mask in
            // WithRenderingLayer; GfxStream.SyncDefaultRenderingLayer emits DefaultRenderingLayer(0)
            // for all Built-in draw paths.
            Assert.Null(FrameBuilder.WithRenderingLayer(36u, null, srp: false));

            // On unmeasured releases, Built-in RP keeps pre-existing WithRenderingLayer behaviour
            // (attaching non-default mask) so unmeasured releases do not drop per-renderer masks.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var unmeasuredProps = FrameBuilder.WithRenderingLayer(36u, null, srp: false);
                Assert.NotNull(unmeasuredProps);
                int rlmId = Shader.PropertyToID("unity_RenderingLayer");
                Assert.True(unmeasuredProps.TryGetValue(rlmId, out var rlmVal));
                Assert.Equal(36u, unchecked((uint)BitConverter.SingleToInt32Bits(((Vector4)rlmVal).x)));
            }

            // Switching from SRP back to Built-in RP leaves RenderPipelineManager.currentPipeline
            // non-null until another SRP renders; CommandBuffer.DrawRenderer and DrawMesh must
            // still emit unity_RenderingLayer = 0 (not 36) because GraphicsSettings.currentRenderPipeline == null.
            var prevPipeline = GraphicsSettings.defaultRenderPipeline;
            var prevNames = QualitySettings.names;
            int prevQuality = QualitySettings.GetQualityLevel();
            var prevLevel0 = QualitySettings.GetRenderPipelineAssetAt(0);
            var srp = ScriptableObject.CreateInstance<DummyPipelineAsset>();
            m_Objects.Add(srp);
            try
            {
                // Startup in Built-in RP (before any FrameBuilder.Render): ExecuteCommandBuffer,
                // Graphics.Blit, Graphics.DrawMeshNow, and CustomRenderTexture initialization must
                // each sync DefaultRenderingLayer(0) on first use.
                GraphicsSettings.defaultRenderPipeline = null;
                var startupMesh = MakeQuad();
                var startupMat = MakeMaterial();
                var startupRt = new RenderTexture(4, 4, 0);
                startupRt.Create();
                m_Objects.Add(startupRt);

                GfxStream.ResetDefaultRenderingLayerForTests();
                using (var startupCb = new CommandBuffer { name = "StartupBuiltin" })
                {
                    int startupStart = GfxStream.RecordedLength;
                    Graphics.ExecuteCommandBuffer(startupCb);
                    var startupStream = GfxStream.CopyForTests(startupStart);
                    Assert.True(startupStream.Length >= 5 && startupStream[0] == 41 && startupStream[1] == 0
                        && startupStream[2] == 0 && startupStream[3] == 0 && startupStream[4] == 0);
                }

                GfxStream.ResetDefaultRenderingLayerForTests();
                int blitStart = GfxStream.RecordedLength;
                Graphics.Blit(null, startupRt, startupMat, 0);
                var blitStream = GfxStream.CopyForTests(blitStart);
                Assert.True(blitStream.Length >= 5 && blitStream[0] == 41 && blitStream[1] == 0
                    && blitStream[2] == 0 && blitStream[3] == 0 && blitStream[4] == 0);

                GfxStream.ResetDefaultRenderingLayerForTests();
                startupMat.SetPass(0);
                int drawNowStart = GfxStream.RecordedLength;
                Graphics.DrawMeshNow(startupMesh, Matrix4x4.identity, 0);
                var drawNowStream = GfxStream.CopyForTests(drawNowStart);
                Assert.True(drawNowStream.Length >= 5 && drawNowStream[0] == 41 && drawNowStream[1] == 0
                    && drawNowStream[2] == 0 && drawNowStream[3] == 0 && drawNowStream[4] == 0);

                GfxStream.ResetDefaultRenderingLayerForTests();
                var crt = new CustomRenderTexture(4, 4)
                {
                    initializationSource = CustomRenderTextureInitializationSource.Material,
                    initializationMaterial = startupMat,
                };
                m_Objects.Add(crt);
                CustomRenderTextureManager.BeginPlayMode();
                int crtStart = GfxStream.RecordedLength;
                crt.Initialize();
                CustomRenderTextureManager.UpdateAll();
                var crtStream = GfxStream.CopyForTests(crtStart);
                Assert.True(crtStream.Length >= 5 && crtStream[0] == 41 && crtStream[1] == 0
                    && crtStream[2] == 0 && crtStream[3] == 0 && crtStream[4] == 0);

                // Exercise CustomRenderTexture.DrawBatch sync (color-only init + material update).
                var crtBatchMat = new Material(Shader.Find("Hidden/BlitCopy"));
                m_Objects.Add(crtBatchMat);
                var crtUpdate = new CustomRenderTexture(4, 4)
                {
                    initializationSource = CustomRenderTextureInitializationSource.TextureAndColor,
                    initializationMode = CustomRenderTextureUpdateMode.OnDemand,
                    updateMode = CustomRenderTextureUpdateMode.OnDemand,
                    material = crtBatchMat,
                };
                m_Objects.Add(crtUpdate);
                CustomRenderTextureManager.BeginPlayMode();
                CustomRenderTextureManager.UpdateAll(); // finish initial Load() before capturing DrawBatch
                Assert.True(crtUpdate.m_Loaded);
                Assert.NotNull(crtBatchMat.shader);
                Assert.True(crtBatchMat.passCount >= 1); // warm pass info before capturing GfxStream
                GfxStream.Flush();
                GfxStream.ResetDefaultRenderingLayerForTests();
                CustomRenderTextureManager.BeginPlayMode();
                int crtBatchStart = GfxStream.RecordedLength;
                crtUpdate.Update();
                CustomRenderTextureManager.UpdateAll();
                var crtBatchStream = GfxStream.CopyForTests(crtBatchStart);
                Assert.Equal(new byte[] { 41, 0, 0, 0, 0 }, crtBatchStream.Length >= 5 ? crtBatchStream[..5] : crtBatchStream);

                GfxStream.ResetDefaultRenderingLayerForTests();
                var camGo = new GameObject("SwitchCam");
                m_Objects.Add(camGo);
                var cam = camGo.AddComponent<Camera>();
                GraphicsSettings.defaultRenderPipeline = srp;
                cam.Render();
                Assert.NotNull(RenderPipelineManager.currentPipeline);

                int switchStart = GfxStream.RecordedLength;
                GraphicsSettings.defaultRenderPipeline = null;
                Assert.Null(GraphicsSettings.currentRenderPipeline);
                Assert.NotNull(RenderPipelineManager.currentPipeline);
                var switchStream = GfxStream.CopyForTests(switchStart);
                Assert.Equal(new byte[] { 41, 0, 0, 0, 0 }, switchStream);

                // Calling SyncDefaultRenderingLayer again without changing pipeline emits nothing.
                int noopStart = GfxStream.RecordedLength;
                GfxStream.SyncDefaultRenderingLayer();
                Assert.Empty(GfxStream.CopyForTests(noopStart));

                var go = new GameObject("SwitchQuad");
                m_Objects.Add(go);
                var mesh = MakeQuad();
                var mat = MakeMaterial();
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;
                mr.renderingLayerMask = 36u;

                using var cb = new CommandBuffer { name = "BuiltinAfterSrp" };
                cb.DrawRenderer(mr, mat, 0, 0);
                cb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0);
                GfxStream.Flush();
                int start = GfxStream.RecordedLength;
                cb.Execute(new CommandBuffer.Context());
                var stream = GfxStream.CopyForTests(start);
                // Built-in draws must not inject per-draw unity_RenderingLayer properties (the
                // pipeline-level DefaultRenderingLayer(0) state supplies the default zero-alloc).
                Assert.Empty(InspectDrawRenderingLayers(stream));

                // Switching Built-in <-> SRP via QualitySettings.SetQualityLevel emits
                // DefaultRenderingLayer(1)/(0), and RenderPipelineManager.Render also syncs if
                // native state was reset before Camera.Render().
                QualitySettings.Internal_SetNames(new[] { "Builtin", "Srp" });
                QualitySettings.SetQualityLevel(1);
                QualitySettings.renderPipeline = srp;
                QualitySettings.SetQualityLevel(0);
                QualitySettings.renderPipeline = null;
                cam.Render(); // Built-in: DefaultRenderingLayer is 0.
                int qlSetStart = GfxStream.RecordedLength;
                QualitySettings.SetQualityLevel(1); // Now SRP: SetQualityLevel emits DefaultRenderingLayer(1).
                Assert.Equal(new byte[] { 41, 1, 0, 0, 0 }, GfxStream.CopyForTests(qlSetStart));
                int qlBackStart = GfxStream.RecordedLength;
                QualitySettings.SetQualityLevel(0); // Back to Built-in: emits DefaultRenderingLayer(0).
                Assert.Equal(new byte[] { 41, 0, 0, 0, 0 }, GfxStream.CopyForTests(qlBackStart));
                // Also verify RenderPipelineManager.Render syncs DefaultRenderingLayer(1) directly.
                QualitySettings.Internal_SetInitialQualityLevel(1);
                int rpmStart = GfxStream.RecordedLength;
                cam.Render();
                var rpmStream = GfxStream.CopyForTests(rpmStart);
                Assert.True(rpmStream.Length >= 5 && rpmStream[0] == 41 && rpmStream[1] == 1
                    && rpmStream[2] == 0 && rpmStream[3] == 0 && rpmStream[4] == 0);
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.ClearPipelineCache();
                QualitySettings.Internal_SetInitialQualityLevel(prevQuality);

                // Switching back to SRP emits DefaultRenderingLayer(1) once.
                GraphicsSettings.defaultRenderPipeline = null;
                GfxStream.SyncDefaultRenderingLayer();
                int srpStart = GfxStream.RecordedLength;
                GraphicsSettings.defaultRenderPipeline = srp;
                Assert.Equal(new byte[] { 41, 1, 0, 0, 0 }, GfxStream.CopyForTests(srpStart));
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevPipeline;
                QualitySettings.Internal_SetNames(prevNames);
                QualitySettings.ClearPipelineCache();
                QualitySettings.Internal_SetInitialQualityLevel(prevQuality);
                if (prevLevel0 != null) QualitySettings.renderPipeline = prevLevel0;
                RenderPipelineManager.CleanupRenderPipeline();
                CustomRenderTextureManager.BeginPlayMode();
                GfxStream.ResetDefaultRenderingLayerForTests();
                GfxStream.Flush();
            }

            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Stubs.Forget("Graphics.RenderMeshInstanced custom struct prevObjectToWorld");
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                var mesh = MakeQuad();
                var mat = MakeMaterial(instancing: true);
                var rp = new RenderParams(mat) { motionVectorMode = MotionVectorGenerationMode.Object };
                Graphics.RenderMeshInstanced(rp, mesh, 0, new[] { new CustomInstancedData { objectToWorld = Matrix4x4.identity, prevObjectToWorld = Matrix4x4.identity } });
                Assert.Contains(logs, m => m.Contains("custom struct prevObjectToWorld", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("Graphics.RenderMeshInstanced custom struct prevObjectToWorld");
            }
        }

        static List<uint> InspectDrawRenderingLayers(byte[] stream)
        {
            var result = new List<uint>();
            var nameTable = new Dictionary<uint, string> { [0] = "" };
            int pos = 0;
            while (pos < stream.Length)
            {
                byte op = stream[pos++];
                switch (op)
                {
                    case 44: // DefineStringOp
                    {
                        uint id = BitConverter.ToUInt32(stream, pos);
                        int len = BitConverter.ToInt32(stream, pos + 4);
                        pos += 8;
                        nameTable[id] = System.Text.Encoding.UTF8.GetString(stream, pos, len);
                        pos += len;
                        break;
                    }
                    case 41: // DefaultRenderingLayerOp
                        pos += 4;
                        break;
                    case 18: // StateOverrideOp
                        pos += stream[pos++] == 0 ? 0 : 4 + 29;
                        break;
                    case 9: // DrawOp
                    {
                        pos += 8 + 4 + 8 + 4 + 64 + 16 + 8 + 1 + 16;
                        uint count = BitConverter.ToUInt32(stream, pos);
                        pos += 4;
                        for (uint i = 0; i < count; i++)
                        {
                            uint nameId = BitConverter.ToUInt32(stream, pos);
                            pos += 4;
                            byte kind = stream[pos++];
                            if (nameTable.TryGetValue(nameId, out var name) && name == "unity_RenderingLayer" && kind == GfxStream.VectorKind)
                                result.Add(BitConverter.ToUInt32(stream, pos));
                            switch (kind)
                            {
                                case GfxStream.FloatKind:
                                case GfxStream.IntKind:
                                case GfxStream.ArrayRefKind:
                                    pos += 4;
                                    break;
                                case GfxStream.VectorKind:
                                    pos += 16;
                                    break;
                                case GfxStream.MatrixKind:
                                    pos += 64;
                                    break;
                                case GfxStream.TextureKind:
                                    pos += 24;
                                    break;
                                case GfxStream.BufferKind:
                                    pos += 8;
                                    break;
                                case GfxStream.ArrayKind:
                                {
                                    int floats = BitConverter.ToInt32(stream, pos + 4);
                                    pos += 8 + floats * 4;
                                    break;
                                }
                                case GfxStream.SharedArrayKind:
                                {
                                    int floats = BitConverter.ToInt32(stream, pos + 8);
                                    pos += 12 + floats * 4;
                                    break;
                                }
                                default:
                                    throw new InvalidOperationException($"Unexpected property kind {kind}");
                            }
                        }
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unexpected GfxStream op {op} at {pos - 1}");
                }
            }
            return result;
        }

        [Fact]
        public void LeftOutExcludesMotionVectorObjectsOnlyWhenPassExistsAndIsEnabled()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            ShaderPassInfo.ResetForTests();
            try
            {
                ShaderPassInfo.s_CallForTests = name =>
                {
                    if (name.Contains("NoMvShader", StringComparison.Ordinal))
                        return "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{},\"passes\":[{\"name\":\"Unlit\",\"tags\":{\"LightMode\":\"SRPDefaultUnlit\"}}]}";
                    return "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{},\"passes\":[{\"name\":\"Unlit\",\"tags\":{\"LightMode\":\"SRPDefaultUnlit\"}},{\"name\":\"MotionVectors\",\"tags\":{\"LightMode\":\"MotionVectors\"}}]}";
                };
                var withMvShader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/WithMvShader\" { SubShader { Pass {} } }");
                var noMvShader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/NoMvShader\" { SubShader { Pass {} } }");
                m_Objects.Add(withMvShader);
                m_Objects.Add(noMvShader);

                var enabledMat = new Material(withMvShader);
                var disabledMat = new Material(withMvShader);
                disabledMat.SetShaderPassEnabled("MotionVectors", false);
                var noMvMat = new Material(noMvShader);
                m_Objects.Add(enabledMat);
                m_Objects.Add(disabledMat);
                m_Objects.Add(noMvMat);

                var drawing = new DrawingSettings(new ShaderTagId("SRPDefaultUnlit"), default);
                var range = RenderQueueRange.all;
                FrameBuilder.s_PassTagScratch.Clear();
                FrameBuilder.s_PassTagScratch.Add("SRPDefaultUnlit");

                var camItem = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Camera };
                var objEnabled = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Object };
                var forceEnabled = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };
                var objDisabled = new FrameBuilder.DrawItem { Material = disabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Object };
                var forceDisabled = new FrameBuilder.DrawItem { Material = disabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };
                var objNoMv = new FrameBuilder.DrawItem { Material = noMvMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Object };
                var forceNoMv = new FrameBuilder.DrawItem { Material = noMvMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };

                Assert.False(FrameBuilder.LeftOut(camItem, range, drawing, motion: false, excludeMotion: true));
                Assert.True(FrameBuilder.LeftOut(objEnabled, range, drawing, motion: false, excludeMotion: true));
                Assert.True(FrameBuilder.LeftOut(forceEnabled, range, drawing, motion: false, excludeMotion: true));
                Assert.False(FrameBuilder.LeftOut(objDisabled, range, drawing, motion: false, excludeMotion: true));
                Assert.False(FrameBuilder.LeftOut(forceDisabled, range, drawing, motion: false, excludeMotion: true));
                Assert.False(FrameBuilder.LeftOut(objNoMv, range, drawing, motion: false, excludeMotion: true));
                Assert.False(FrameBuilder.LeftOut(forceNoMv, range, drawing, motion: false, excludeMotion: true));
                Assert.False(FrameBuilder.LeftOut(objEnabled, range, drawing, motion: false, excludeMotion: false));
            }
            finally
            {
                FrameBuilder.s_PassTagScratch.Clear();
                ShaderPassInfo.ResetForTests();
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsWarnUnhonouredAndSkipsMeasuredQueuedMotionAndPriority()
        {
            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            Stubs.Forget("Graphics.Render* RenderParams.renderingLayerMask");
            Stubs.Forget("Graphics.Render* RenderParams.rendererPriority");
            Stubs.Forget("Graphics.Render* RenderParams.motionVectorMode");
            try
            {
                Debug.unityLogger.logHandler = new CaptureHandler(logs);
                var mat = MakeMaterial();
                var rp = new RenderParams(mat)
                {
                    renderingLayerMask = 4u,
                    rendererPriority = 9,
                    motionVectorMode = MotionVectorGenerationMode.Object,
                };
                Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 6, 1);

                Assert.Contains(logs, m => m.Contains("RenderParams.renderingLayerMask", StringComparison.Ordinal));
                Assert.Contains(logs, m => m.Contains("RenderParams.rendererPriority", StringComparison.Ordinal));
                Assert.Contains(logs, m => m.Contains("RenderParams.motionVectorMode", StringComparison.Ordinal));

                var q = Immediate.Queued[0];
                Assert.Equal(0, q.RendererPriority);
                Assert.Equal(MotionVectorGenerationMode.Camera, q.MotionVectorMode);

                var item = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = Matrix4x4.identity };
                Assert.False(FrameBuilder.ObjectMotion(item, out _, out _, out _));

                var low = new FrameBuilder.DrawItem { RendererPriority = -5, Sequence = 2 };
                var high = new FrameBuilder.DrawItem { RendererPriority = 5, Sequence = 1 };
                Assert.True(FrameBuilder.CompareForList(high, low, SortingCriteria.RendererPriority) < 0);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("Graphics.Render* RenderParams.renderingLayerMask");
                Stubs.Forget("Graphics.Render* RenderParams.rendererPriority");
                Stubs.Forget("Graphics.Render* RenderParams.motionVectorMode");
            }
        }

        sealed class CaptureHandler : ILogHandler
        {
            readonly List<string> m_Logs;
            public CaptureHandler(List<string> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => m_Logs.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) => m_Logs.Add(exception.ToString());
        }
    }
}
