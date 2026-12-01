using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public sealed class CullingIndexListsTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly Mesh m_Quad;
        readonly Shader m_Shader;
        readonly Material m_Material;

        public CullingIndexListsTests()
        {
            m_Quad = new Mesh();
            m_Quad.vertices = new[]
            {
                new Vector3(-1f, -1f, 0f),
                new Vector3(1f, -1f, 0f),
                new Vector3(1f, 1f, 0f),
                new Vector3(-1f, 1f, 0f),
            };
            m_Quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            m_Quad.RecalculateBounds();
            m_Shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/CullIndexLists\" { SubShader { Pass { } } }");
            m_Material = new Material(m_Shader);
        }

        public void Dispose()
        {
            Culling.EndFrame();
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
            Object.DestroyImmediate(m_Quad);
            Object.DestroyImmediate(m_Material);
            Object.DestroyImmediate(m_Shader);
        }

        Camera MakeCamera()
        {
            var go = new GameObject("CullIndexCam");
            go.transform.position = new Vector3(0f, 0f, -10f);
            var cam = go.AddComponent<Camera>();
            cam.enabled = false;
            cam.orthographic = true;
            cam.orthographicSize = 5f;
            cam.nearClipPlane = 0.1f;
            cam.farClipPlane = 100f;
            m_Objects.Add(go);
            return cam;
        }

        MeshRenderer MakeRenderer(string name, Vector3 pos, ReflectionProbeUsage usage = ReflectionProbeUsage.BlendProbes)
        {
            var go = new GameObject(name);
            go.transform.position = pos;
            go.AddComponent<MeshFilter>().sharedMesh = m_Quad;
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterial = m_Material;
            mr.reflectionProbeUsage = usage;
            m_Objects.Add(go);
            return mr;
        }

        Light MakeLight(string name, LightType type, Vector3 pos, float range, float intensity)
        {
            var go = new GameObject(name);
            go.transform.position = pos;
            var l = go.AddComponent<Light>();
            l.type = type;
            l.range = range;
            l.intensity = intensity;
            m_Objects.Add(go);
            return l;
        }

        ReflectionProbe MakeProbe(string name, Vector3 pos, Vector3 size, int importance)
        {
            var go = new GameObject(name);
            go.transform.position = pos;
            var p = go.AddComponent<ReflectionProbe>();
            p.size = size;
            p.importance = importance;
            p.mode = ReflectionProbeMode.Custom;
            m_Objects.Add(go);
            return p;
        }

        static CullingResults Cull(Camera cam, Action<ScriptableCullingParameters> configure = null)
        {
            Assert.True(cam.TryGetCullingParameters(out var p));
            if (configure != null)
            {
                // Struct copy only for inspection; use overload below when mutating.
                configure(p);
            }
            var ctx = ScriptableRenderContext.Begin();
            return ctx.Cull(ref p);
        }

        delegate void ConfigureParams(ref ScriptableCullingParameters p);

        static CullingResults CullWith(Camera cam, ConfigureParams configure)
        {
            Assert.True(cam.TryGetCullingParameters(out var p));
            configure?.Invoke(ref p);
            var ctx = ScriptableRenderContext.Begin();
            return ctx.Cull(ref p);
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void MeasuredCountsMappingBufferValidationAndOffsetsMatchReference()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera();
            var r0 = MakeRenderer("R0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            var r1 = MakeRenderer("R1", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            var rShadow = MakeRenderer("RShadow", Vector3.zero, ReflectionProbeUsage.BlendProbes);
            rShadow.shadowCastingMode = ShadowCastingMode.ShadowsOnly;

            MakeLight("Dir0", LightType.Directional, Vector3.zero, 0f, 1f);
            MakeLight("PtShared", LightType.Point, Vector3.zero, 5f, 1.5f);
            MakeLight("PtRight", LightType.Point, new Vector3(3f, 0f, 0f), 2.5f, 3f);
            MakeProbe("ProbeShared", Vector3.zero, new Vector3(10f, 6f, 6f), 1);
            MakeProbe("ProbeRight", new Vector3(2.5f, 0f, 0f), new Vector3(3f, 6f, 6f), 2);

            var cull = Cull(cam);
            Assert.Equal(5, cull.lightIndexCount);
            Assert.Equal(3, cull.reflectionProbeIndexCount);
            Assert.Equal(8, cull.lightAndReflectionProbeIndexCount);
            Assert.Equal(0, Culling.RendererLightOffset(cull.Data, r0));
            Assert.Equal(2, Culling.RendererLightOffset(cull.Data, r1));
            Assert.Equal(0, Culling.RendererLightOffset(cull.Data, rShadow));

            // Remap lights and probes
            var lmap = cull.GetLightIndexMap(Allocator.Temp);
            try
            {
                for (int i = 0; i < lmap.Length; i++)
                {
                    var name = cull.visibleLights[i].light.name;
                    lmap[i] = name == "Dir0" ? -1 : name == "PtShared" ? 10 : 20;
                }
                cull.SetLightIndexMap(lmap);
            }
            finally { lmap.Dispose(); }

            var pmap = cull.GetReflectionProbeIndexMap(Allocator.Temp);
            try
            {
                for (int i = 0; i < pmap.Length; i++)
                    pmap[i] = cull.visibleReflectionProbes[i].reflectionProbe.name == "ProbeRight" ? 7 : -1;
                cull.SetReflectionProbeIndexMap(pmap);
            }
            finally { pmap.Dispose(); }

            Assert.Equal(3, cull.lightIndexCount);
            Assert.Equal(1, cull.reflectionProbeIndexCount);
            Assert.Equal(4, cull.lightAndReflectionProbeIndexCount);
            Assert.Equal(new[] { 10, 20, 10 }, cull.Data.LightIndices);
            Assert.Equal(new[] { 7 }, cull.Data.ProbeIndices);
            Assert.Equal(0, Culling.RendererLightOffset(cull.Data, r0));
            Assert.Equal(1, Culling.RendererLightOffset(cull.Data, r1));

            // ApplyPerObjectLights sets unity_LightData.x to each renderer's light offset
            var items = new List<FrameBuilder.DrawItem>
            {
                new FrameBuilder.DrawItem { Renderer = r0 },
                new FrameBuilder.DrawItem { Renderer = r1 },
            };
            FrameBuilder.ApplyPerObjectLights(cull.Data, items, 0, false);
            int lightDataId = Shader.PropertyToID("unity_LightData");
            Assert.Equal(new Vector4(0f, 1f, 1f, 0f), (Vector4)items[0].Properties[lightDataId]);
            Assert.Equal(new Vector4(1f, 2f, 1f, 0f), (Vector4)items[1].Properties[lightDataId]);

            // Buffer size errors match Unity 6000.0.71f1 verbatim (null, tiny, disposed)
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                cull.FillLightAndReflectionProbeIndices((ComputeBuffer)null);
                cull.FillLightAndReflectionProbeIndices((GraphicsBuffer)null);
                using (var tiny = new ComputeBuffer(1, 4))
                    cull.FillLightAndReflectionProbeIndices(tiny);
                using (var tinyG = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 3, 4))
                    cull.FillLightAndReflectionProbeIndices(tinyG);
                var disposed = new ComputeBuffer(8, 4);
                disposed.Dispose();
                cull.FillLightAndReflectionProbeIndices(disposed);
                // Exact byte match with stride 8 (2 * 8 == 16 bytes) succeeds silently
                using (var okStride8 = new ComputeBuffer(2, 8))
                    cull.FillLightAndReflectionProbeIndices(okStride8);
            }
            finally { logger.logHandler = prev; }

            Assert.Equal(5, capture.Entries.Count);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 0 bytes, size required: 16 bytes (light count: 3, probe count: 1)"), capture.Entries[0]);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 0 bytes, size required: 16 bytes (light count: 3, probe count: 1)"), capture.Entries[1]);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 4 bytes, size required: 16 bytes (light count: 3, probe count: 1)"), capture.Entries[2]);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 12 bytes, size required: 16 bytes (light count: 3, probe count: 1)"), capture.Entries[3]);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 0 bytes, size required: 16 bytes (light count: 3, probe count: 1)"), capture.Entries[4]);
        }

        [Fact]
        public void ProbeUsageAnchorOrderingAndEmptyNullBufferMatchReference()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera();

            // Empty cull: null buffer still logs the 0-byte error; valid buffer succeeds silently
            var emptyCull = Cull(cam);
            Assert.Equal(0, emptyCull.lightAndReflectionProbeIndexCount);
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                emptyCull.FillLightAndReflectionProbeIndices((ComputeBuffer)null);
                using (var okBuf = new ComputeBuffer(1, 4))
                    emptyCull.FillLightAndReflectionProbeIndices(okBuf);
            }
            finally { logger.logHandler = prev; }
            Assert.Single(capture.Entries);
            Assert.Equal((LogType.Error, "FillLightAndReflectionProbeIndices GraphicsBuffer size must be big enough to hold the full light and reflection probe index count. Size was: 0 bytes, size required: 0 bytes (light count: 0, probe count: 0)"), capture.Entries[0]);
            Culling.EndFrame();

            // ReflectionProbeUsage.Off vs Simple, probeAnchor inside/outside, sorting criteria order
            var rOff = MakeRenderer("ROff", Vector3.zero, ReflectionProbeUsage.Off);
            var rSimple = MakeRenderer("RSimple", Vector3.zero, ReflectionProbeUsage.Simple);
            var rAnchor = MakeRenderer("RAnchor", new Vector3(-3f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            var anchor = new GameObject("Anchor");
            anchor.transform.position = new Vector3(3f, 0f, 0f);
            m_Objects.Add(anchor);
            rAnchor.probeAnchor = anchor.transform;

            MakeProbe("ProbeHigh", new Vector3(0f, 0f, 0f), new Vector3(8f, 6f, 6f), 5);
            MakeProbe("ProbeLow", new Vector3(0f, 0f, 0f), new Vector3(10f, 6f, 6f), 1);

            var sortedCull = CullWith(cam, (ref ScriptableCullingParameters p) =>
                p.reflectionProbeSortingCriteria = ReflectionProbeSortingCriteria.ImportanceThenSize);
            // ProbeLow (idx 0) then ProbeHigh (idx 1). ROff: 0, RSimple: [0, 1], RAnchor (at x=+3): inside both [0, 1].
            Assert.Equal("ProbeLow", sortedCull.visibleReflectionProbes[0].reflectionProbe.name);
            Assert.Equal("ProbeHigh", sortedCull.visibleReflectionProbes[1].reflectionProbe.name);
            Assert.Equal(4, sortedCull.reflectionProbeIndexCount);
            Assert.Equal(new[] { 0, 1, 0, 1 }, sortedCull.Data.ProbeIndices);

            // Move anchor outside both probes -> RAnchor gets 0 probes
            anchor.transform.position = new Vector3(40f, 0f, 0f);
            var outsideCull = CullWith(cam, (ref ScriptableCullingParameters p) =>
                p.reflectionProbeSortingCriteria = ReflectionProbeSortingCriteria.None);
            Assert.Equal("ProbeHigh", outsideCull.visibleReflectionProbes[0].reflectionProbe.name);
            Assert.Equal("ProbeLow", outsideCull.visibleReflectionProbes[1].reflectionProbe.name);
            Assert.Equal(2, outsideCull.reflectionProbeIndexCount);
            Assert.Equal(new[] { 0, 1 }, outsideCull.Data.ProbeIndices);
            Assert.NotNull(rOff);
            Assert.NotNull(rSimple);
        }

        [Fact]
        public void ManyLightsAndDefaultMainLightFallbackMatchReference()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera();
            var r0 = MakeRenderer("R0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            var r1 = MakeRenderer("R1", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            for (int i = 0; i < 10; i++)
                MakeLight("Pt" + i, LightType.Point, new Vector3(-2.5f, (i - 4.5f) * 0.1f, 0f), 2f, 1f + i * 0.2f);
            MakeLight("PtR1", LightType.Point, new Vector3(2.5f, 0f, 0f), 2f, 1f);

            var cull = Cull(cam);
            Assert.Equal(11, cull.lightIndexCount);
            Assert.Equal(0, Culling.RendererLightOffset(cull.Data, r0));
            Assert.Equal(10, Culling.RendererLightOffset(cull.Data, r1));

            // Default mainLightIndex (-1) with no directional light => unity_LightData.z == 0
            var items = new List<FrameBuilder.DrawItem>
            {
                new FrameBuilder.DrawItem { Renderer = r0 },
                new FrameBuilder.DrawItem { Renderer = r1 },
            };
            FrameBuilder.ApplyPerObjectLights(cull.Data, items, -1, false);
            int lightDataId = Shader.PropertyToID("unity_LightData");
            Assert.Equal(new Vector4(0f, 10f, 0f, 0f), (Vector4)items[0].Properties[lightDataId]);
            Assert.Equal(new Vector4(10f, 1f, 0f, 0f), (Vector4)items[1].Properties[lightDataId]);

            // Add a directional light masked to layer 8 only vs layer 0
            var dir = MakeLight("Dir", LightType.Directional, Vector3.zero, 0f, 1f);
            dir.cullingMask = 1 << 8;
            var cullMasked = Cull(cam);
            var maskedLight = FrameBuilder.PerObjectLights(cullMasked.Data, r0.bounds, 0, false, -1, 0);
            Assert.Equal(0f, ((Vector4)maskedLight[lightDataId]).z);

            dir.cullingMask = ~0;
            var cullUnmasked = Cull(cam);
            var unmaskedLight = FrameBuilder.PerObjectLights(cullUnmasked.Data, r0.bounds, 0, false, -1, 0);
            Assert.Equal(1f, ((Vector4)unmaskedLight[lightDataId]).z);
        }

        [Fact]
        public void DefaultMainLightUsesSunRankAndRotatedProbesQueuedDrawsAndWarningsMatchReference()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var cam = MakeCamera();
            int lightDataId = Shader.PropertyToID("unity_LightData");

            // 1. Two directional lights: shadowed dimmer unmasked beats unshadowed brighter masked (SunRank)
            var r0 = MakeRenderer("R0", Vector3.zero, ReflectionProbeUsage.Off);
            r0.gameObject.layer = 0;
            var lBright = MakeLight("DirBright", LightType.Directional, Vector3.zero, 0f, 2f);
            lBright.shadows = LightShadows.None;
            lBright.cullingMask = 1 << 8;
            var lShadow = MakeLight("DirShadow", LightType.Directional, Vector3.zero, 0f, 1f);
            lShadow.shadows = LightShadows.Soft;
            lShadow.cullingMask = ~0;
            var cullShadow = Cull(cam);
            var resShadow = FrameBuilder.PerObjectLights(cullShadow.Data, r0.bounds, 0, false, -1, 0);
            Assert.Equal(1f, ((Vector4)resShadow[lightDataId]).z);
            Object.DestroyImmediate(lBright.gameObject);
            Object.DestroyImmediate(lShadow.gameObject);
            Culling.EndFrame();

            // 2. Luminance weights (0.3r + 0.59g): Green (1.0 -> 0.59) beats Red (1.965 -> 0.5895)
            var lRed = MakeLight("DirRed", LightType.Directional, Vector3.zero, 0f, 1.965f);
            lRed.color = new Color(1f, 0f, 0f);
            lRed.shadows = LightShadows.None;
            lRed.cullingMask = 1 << 8;
            var lGreen = MakeLight("DirGreen", LightType.Directional, Vector3.zero, 0f, 1.0f);
            lGreen.color = new Color(0f, 1f, 0f);
            lGreen.shadows = LightShadows.None;
            lGreen.cullingMask = ~0;
            var cullLuma = Cull(cam);
            var resLuma = FrameBuilder.PerObjectLights(cullLuma.Data, r0.bounds, 0, false, -1, 0);
            Assert.Equal(1f, ((Vector4)resLuma[lightDataId]).z);
            Object.DestroyImmediate(lRed.gameObject);
            Object.DestroyImmediate(lGreen.gameObject);
            Culling.EndFrame();

            // 3. RenderSettings.sun does NOT override brighter unshadowed directional light
            var prevSun = RenderSettings.sun;
            var lBright2 = MakeLight("DirBright2", LightType.Directional, Vector3.zero, 0f, 3f);
            lBright2.shadows = LightShadows.None;
            lBright2.cullingMask = 1 << 8;
            var lSun = MakeLight("DirSun", LightType.Directional, Vector3.zero, 0f, 0.5f);
            lSun.shadows = LightShadows.None;
            lSun.cullingMask = ~0;
            RenderSettings.sun = lSun;
            try
            {
                var cullSun = Cull(cam);
                var resSun = FrameBuilder.PerObjectLights(cullSun.Data, r0.bounds, 0, false, -1, 0);
                Assert.Equal(0f, ((Vector4)resSun[lightDataId]).z);
            }
            finally
            {
                RenderSettings.sun = prevSun;
                Object.DestroyImmediate(lBright2.gameObject);
                Object.DestroyImmediate(lSun.gameObject);
                Culling.EndFrame();
            }

            // 4. Rotated probe uses axis-aligned bounds (ignoring probe rotation)
            Object.DestroyImmediate(r0.gameObject);
            var probe = MakeProbe("ProbeRot", Vector3.zero, new Vector3(1f, 4f, 6f), 1);
            probe.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
            var rInObb = MakeRenderer("RInObb", new Vector3(2f, 0f, 2f), ReflectionProbeUsage.BlendProbes);
            rInObb.transform.localScale = Vector3.one * 0.1f;
            var cullRot = Cull(cam);
            Assert.Equal(0, cullRot.reflectionProbeIndexCount);
            Object.DestroyImmediate(rInObb.gameObject);
            Object.DestroyImmediate(probe.gameObject);
            Culling.EndFrame();

            // 5. Queued Graphics.DrawMesh contributes to lightIndexCount (0 probes), and light-only access does not build ProbeIndices
            MakeLight("PtQ", LightType.Point, Vector3.zero, 5f, 1f);
            MakeProbe("ProbeQ", Vector3.zero, new Vector3(6f, 6f, 6f), 1);
            Graphics.DrawMesh(m_Quad, Matrix4x4.identity, m_Material, 0, cam);
            var cullQ = Cull(cam);
            Assert.Equal(1, cullQ.lightIndexCount);
            Assert.False(cullQ.Data.ProbeIndicesBuilt);
            Assert.Equal(0, cullQ.reflectionProbeIndexCount);
            Assert.True(cullQ.Data.ProbeIndicesBuilt);

            // 6. Repeated SetLightIndexMap / SetReflectionProbeIndexMap on same CullingResults emits Stubs.Ignored once
            Stubs.Forget("CullingResults.SetLightIndexMap(repeated)");
            Stubs.Forget("CullingResults.SetReflectionProbeIndexMap(repeated)");
            var logger = Debug.unityLogger;
            var prevHandler = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                var lm = cullQ.GetLightIndexMap(Allocator.Temp);
                var pm = cullQ.GetReflectionProbeIndexMap(Allocator.Temp);
                try
                {
                    cullQ.SetLightIndexMap(lm);
                    cullQ.SetLightIndexMap(lm);
                    cullQ.SetReflectionProbeIndexMap(pm);
                    cullQ.SetReflectionProbeIndexMap(pm);
                }
                finally
                {
                    lm.Dispose();
                    pm.Dispose();
                }
            }
            finally { logger.logHandler = prevHandler; }
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.SetLightIndexMap(repeated)"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.SetReflectionProbeIndexMap(repeated)"));
        }

        [Fact]
        public void UnmeasuredReleaseKeepsStubsIgnoredAndZeroOffset()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var cam = MakeCamera();
            var r0 = MakeRenderer("R0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            var r1 = MakeRenderer("R1", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            MakeLight("Dir0", LightType.Directional, Vector3.zero, 0f, 1f);
            MakeProbe("Probe0", Vector3.zero, new Vector3(10f, 6f, 6f), 1);

            var cull = Cull(cam);
            Stubs.Forget("CullingResults.lightIndexCount");
            Stubs.Forget("CullingResults.reflectionProbeIndexCount");
            Stubs.Forget("CullingResults.lightAndReflectionProbeIndexCount");
            Stubs.Forget("CullingResults.FillLightAndReflectionProbeIndices");
            Stubs.Forget("CullingResults.SetReflectionProbeIndexMap");
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                Assert.Equal(0, cull.lightIndexCount);
                Assert.Equal(0, cull.reflectionProbeIndexCount);
                Assert.Equal(0, cull.lightAndReflectionProbeIndexCount);
                cull.FillLightAndReflectionProbeIndices((ComputeBuffer)null);
                cull.FillLightAndReflectionProbeIndices((GraphicsBuffer)null);
                var pmap = cull.GetReflectionProbeIndexMap(Allocator.Temp);
                try { cull.SetReflectionProbeIndexMap(pmap); }
                finally { pmap.Dispose(); }
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.lightIndexCount"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.reflectionProbeIndexCount"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.lightAndReflectionProbeIndexCount"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.FillLightAndReflectionProbeIndices"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("CullingResults.SetReflectionProbeIndexMap"));

            var items = new List<FrameBuilder.DrawItem>
            {
                new FrameBuilder.DrawItem { Renderer = r0 },
                new FrameBuilder.DrawItem { Renderer = r1 },
            };
            FrameBuilder.ApplyPerObjectLights(cull.Data, items, -1, false);
            int lightDataId = Shader.PropertyToID("unity_LightData");
            // Unmeasured release keeps offset 0 and mainLightIndex -1 => z == 0
            Assert.Equal(new Vector4(0f, 1f, 0f, 0f), (Vector4)items[0].Properties[lightDataId]);
            Assert.Equal(new Vector4(0f, 1f, 0f, 0f), (Vector4)items[1].Properties[lightDataId]);
        }
    }
}
