using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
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
            int prevQuality = QualitySettings.GetQualityLevel();
            var prevLevel0 = QualitySettings.GetRenderPipelineAssetAt(0);
            var prevLevel1 = QualitySettings.names.Length > 1 ? QualitySettings.GetRenderPipelineAssetAt(1) : null;
            var srp = ScriptableObject.CreateInstance<DummyPipelineAsset>();
            m_Objects.Add(srp);
            try
            {
                // Startup in Built-in RP (before any FrameBuilder.Render): ExecuteCommandBuffer must
                // sync DefaultRenderingLayer(0) on first use.
                GraphicsSettings.defaultRenderPipeline = null;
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
                int start = GfxStream.RecordedLength;
                cb.Execute(new CommandBuffer.Context());
                var stream = GfxStream.CopyForTests(start);
                // Built-in draws must not inject per-draw unity_RenderingLayer properties (the
                // pipeline-level DefaultRenderingLayer(0) state supplies the default zero-alloc).
                Assert.Empty(InspectDrawRenderingLayers(stream));

                // Switching Built-in -> SRP via QualitySettings.SetQualityLevel followed by
                // Camera.Render() must emit DefaultRenderingLayer(1) inside RenderPipelineManager.Render.
                if (QualitySettings.names.Length > 1)
                {
                    QualitySettings.SetQualityLevel(1);
                    QualitySettings.renderPipeline = srp;
                    QualitySettings.SetQualityLevel(0);
                    QualitySettings.renderPipeline = null;
                    cam.Render(); // Built-in: DefaultRenderingLayer is 0.
                    QualitySettings.SetQualityLevel(1); // Now SRP without touching setter.
                    int qlStart = GfxStream.RecordedLength;
                    cam.Render();
                    var qlStream = GfxStream.CopyForTests(qlStart);
                    Assert.True(qlStream.Length >= 5 && qlStream[0] == 41 && qlStream[1] == 1
                        && qlStream[2] == 0 && qlStream[3] == 0 && qlStream[4] == 0);
                    QualitySettings.SetQualityLevel(0);
                    QualitySettings.renderPipeline = prevLevel0;
                    QualitySettings.SetQualityLevel(1);
                    QualitySettings.renderPipeline = prevLevel1;
                    QualitySettings.SetQualityLevel(prevQuality);
                }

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
                if (QualitySettings.names.Length > 1)
                {
                    QualitySettings.SetQualityLevel(1);
                    QualitySettings.renderPipeline = prevLevel1;
                }
                QualitySettings.SetQualityLevel(0);
                QualitySettings.renderPipeline = prevLevel0;
                QualitySettings.SetQualityLevel(prevQuality);
                RenderPipelineManager.CleanupRenderPipeline();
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
            byte[] needle = System.Text.Encoding.UTF8.GetBytes("unity_RenderingLayer");
            for (int i = 0; i + needle.Length + 17 <= stream.Length; i++)
            {
                bool match = true;
                for (int j = 0; j < needle.Length; j++)
                    if (stream[i + j] != needle[j]) { match = false; break; }
                if (!match) continue;
                int kindPos = i + needle.Length;
                if (stream[kindPos] == GfxStream.VectorKind)
                {
                    uint bits = BitConverter.ToUInt32(stream, kindPos + 1);
                    result.Add(bits);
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
