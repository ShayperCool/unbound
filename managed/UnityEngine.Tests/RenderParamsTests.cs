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

            // Camera mode: no object motion in either SRP or Built-in.
            var camItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Camera };
            Assert.False(FrameBuilder.ObjectMotion(camItem, out _, out _, out _, srp: true));
            Assert.False(FrameBuilder.ObjectMotion(camItem, out _, out _, out _, srp: false));

            // Object with distinct prevObjectToWorld: moving = true, previous = prev in both SRP and Built-in.
            var movedItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = prev };
            Assert.True(FrameBuilder.ObjectMotion(movedItem, out var pSrp, out bool mSrp, out bool fSrp, srp: true));
            Assert.Equal(prev, pSrp);
            Assert.True(mSrp);
            Assert.False(fSrp);
            Assert.True(FrameBuilder.ObjectMotion(movedItem, out var pBi, out bool mBi, out bool fBi, srp: false));
            Assert.Equal(prev, pBi);
            Assert.True(mBi);
            Assert.False(fBi);

            // Object with identical prevObjectToWorld: moving = false, previous = cur.
            var sameItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = cur };
            Assert.True(FrameBuilder.ObjectMotion(sameItem, out pSrp, out mSrp, out fSrp, srp: true));
            Assert.Equal(cur, pSrp);
            Assert.False(mSrp);
            Assert.False(fSrp);
            Assert.True(FrameBuilder.ObjectMotion(sameItem, out pBi, out mBi, out fBi, srp: false));
            Assert.Equal(cur, pBi);
            Assert.False(mBi);
            Assert.False(fBi);

            // Object with prevObjectToWorld == null: SRP uses identity (moving vs cur), Built-in falls back to camera motion (returns false).
            var noPrevItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = null };
            Assert.True(FrameBuilder.ObjectMotion(noPrevItem, out pSrp, out mSrp, out fSrp, srp: true));
            Assert.Equal(Matrix4x4.identity, pSrp);
            Assert.True(mSrp);
            Assert.False(fSrp);
            Assert.False(FrameBuilder.ObjectMotion(noPrevItem, out _, out _, out _, srp: false));

            // Object with prevObjectToWorld == null at identity Model: SRP still reports moving = true
            // (matches srp.mvDisabled.identityNoPrev / procObject / meshPrimObject), Built-in falls back to camera motion.
            var identityNoPrevItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = Matrix4x4.identity, MotionVectorMode = MotionVectorGenerationMode.Object, PrevObjectToWorld = null };
            Assert.True(FrameBuilder.ObjectMotion(identityNoPrevItem, out pSrp, out mSrp, out fSrp, srp: true));
            Assert.Equal(Matrix4x4.identity, pSrp);
            Assert.True(mSrp);
            Assert.False(fSrp);
            Assert.False(FrameBuilder.ObjectMotion(identityNoPrevItem, out _, out _, out _, srp: false));

            // RenderMeshInstanced (MeshInstanceCount > 0): returns false in both SRP and Built-in RP.
            var instItem = new FrameBuilder.DrawItem
            {
                Lighting = ImmediateLighting.Default,
                Model = cur,
                Setup = new DrawSetup { Instances = 1, MeshInstance = 0, MeshInstanceCount = 1 },
                MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion,
            };
            Assert.False(FrameBuilder.ObjectMotion(instItem, out _, out _, out _, srp: true));
            Assert.False(FrameBuilder.ObjectMotion(instItem, out _, out _, out _, srp: false));

            // ForceNoMotion: forceNoMotion = true, moving = true; SRP previous = identity, Built-in previous = Model.
            var forceItem = new FrameBuilder.DrawItem { Lighting = ImmediateLighting.Default, Model = cur, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };
            Assert.True(FrameBuilder.ObjectMotion(forceItem, out pSrp, out mSrp, out fSrp, srp: true));
            Assert.Equal(Matrix4x4.identity, pSrp);
            Assert.True(mSrp);
            Assert.True(fSrp);
            Assert.True(FrameBuilder.ObjectMotion(forceItem, out pBi, out mBi, out fBi, srp: false));
            Assert.Equal(cur, pBi);
            Assert.True(mBi);
            Assert.True(fBi);
        }

        struct CustomInstancedData
        {
            public Matrix4x4 objectToWorld;
            public Matrix4x4 prevObjectToWorld;
        }

        [Fact]
        public void BuiltinRenderingLayerUsesZeroFastPathAndCustomInstancedMotionWarns()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            // Built-in RP (srp: false) returns shared zero-mask dictionary for null properties without copying.
            var a = FrameBuilder.WithRenderingLayer(36u, null, srp: false);
            var b = FrameBuilder.WithRenderingLayer(1u, null, srp: false);
            Assert.Same(a, b);
            int rlmId = Shader.PropertyToID("unity_RenderingLayer");
            Assert.Equal(0, BitConverter.SingleToInt32Bits(((Vector4)a[rlmId]).x));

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

        [Fact]
        public void LeftOutExcludesMotionVectorObjectsOnlyWhenPassEnabled()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var enabledMat = MakeMaterial();
            var disabledMat = MakeMaterial();
            disabledMat.SetShaderPassEnabled("MotionVectors", false);

            var drawing = default(DrawingSettings);
            var range = RenderQueueRange.all;

            var camItem = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Camera };
            var objEnabled = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Object };
            var forceEnabled = new FrameBuilder.DrawItem { Material = enabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };
            var objDisabled = new FrameBuilder.DrawItem { Material = disabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.Object };
            var forceDisabled = new FrameBuilder.DrawItem { Material = disabledMat, Queue = 2000, MotionVectorMode = MotionVectorGenerationMode.ForceNoMotion };

            Assert.False(FrameBuilder.LeftOut(camItem, range, drawing, motion: false, excludeMotion: true));
            Assert.True(FrameBuilder.LeftOut(objEnabled, range, drawing, motion: false, excludeMotion: true));
            Assert.True(FrameBuilder.LeftOut(forceEnabled, range, drawing, motion: false, excludeMotion: true));
            Assert.False(FrameBuilder.LeftOut(objDisabled, range, drawing, motion: false, excludeMotion: true));
            Assert.False(FrameBuilder.LeftOut(forceDisabled, range, drawing, motion: false, excludeMotion: true));
            Assert.False(FrameBuilder.LeftOut(objEnabled, range, drawing, motion: false, excludeMotion: false));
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
                Assert.False(FrameBuilder.ObjectMotion(item, out _, out _, out _, srp: true));
                Assert.False(FrameBuilder.ObjectMotion(item, out _, out _, out _, srp: false));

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
