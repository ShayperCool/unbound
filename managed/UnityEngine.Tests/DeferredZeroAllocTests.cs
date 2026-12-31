using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class DeferredZeroAllocTests
    {
        readonly ITestOutputHelper m_Output;

        public DeferredZeroAllocTests(ITestOutputHelper output) => m_Output = output;

        static Mesh CreateUnitCubeMesh()
        {
            var mesh = new Mesh { name = "DeferredZeroAllocCube" };
            mesh.vertices = new[]
            {
                new Vector3(-0.5f, -0.5f, -0.5f), new Vector3( 0.5f, -0.5f, -0.5f),
                new Vector3( 0.5f,  0.5f, -0.5f), new Vector3(-0.5f,  0.5f, -0.5f),
                new Vector3(-0.5f, -0.5f,  0.5f), new Vector3( 0.5f, -0.5f,  0.5f),
                new Vector3( 0.5f,  0.5f,  0.5f), new Vector3(-0.5f,  0.5f,  0.5f),
            };
            mesh.triangles = new[]
            {
                0, 2, 1, 0, 3, 2,
                4, 5, 6, 4, 6, 7,
                0, 1, 5, 0, 5, 4,
                2, 3, 7, 2, 7, 6,
                0, 4, 7, 0, 7, 3,
                1, 2, 6, 1, 6, 5,
            };
            mesh.RecalculateNormals();
            mesh.RecalculateBounds();
            return mesh;
        }

        static Shader CreateDeferredShader(string name)
        {
            return UnityEditor.ShaderUtil.CreateShaderAsset(
                $"Shader \"{name}\" {{ " +
                $"Properties {{ _Color (\"Color\", Color) = (1,1,1,1) }} " +
                $"SubShader {{ Tags {{ \"Queue\"=\"Geometry\" \"RenderType\"=\"Opaque\" }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"Deferred\" }} }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ShadowCaster\" }} }} }} }}");
        }

        static Shader CreateForwardOnlyShader(string name, string queue)
        {
            return UnityEditor.ShaderUtil.CreateShaderAsset(
                $"Shader \"{name}\" {{ " +
                $"Properties {{ _Color (\"Color\", Color) = (1,1,1,1) }} " +
                $"SubShader {{ Tags {{ \"Queue\"=\"{queue}\" \"RenderType\"=\"Opaque\" }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ForwardBase\" }} }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ShadowCaster\" }} }} }} }}");
        }

        static Shader CreateInternalDeferredShader(string name)
        {
            return UnityEditor.ShaderUtil.CreateShaderAsset(
                $"Shader \"{name}\" {{ " +
                $"Properties {{ _SrcBlend (\"Src\", Float) = 1 _DstBlend (\"Dst\", Float) = 1 _StencilNonBackground (\"Stencil\", Float) = 128 }} " +
                $"SubShader {{ " +
                $"Pass {{ Name \"Pass0\" }} " +
                $"Pass {{ Name \"Pass1\" }} }} }}");
        }

        static Func<string, string> CreateDeferredPassResolver() => name =>
        {
            if (name != null && name.Contains("DeferredLit", StringComparison.Ordinal))
            {
                return "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Deferred\",\"tags\":{\"LightMode\":\"Deferred\"},\"lighting\":true},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";
            }
            if (name != null && name.Contains("ForwardOnly", StringComparison.Ordinal))
            {
                return "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":true},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";
            }
            return "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                + "{\"name\":\"Pass0\",\"tags\":{},\"lighting\":false},"
                + "{\"name\":\"Pass1\",\"tags\":{},\"lighting\":false}"
                + "]}";
        };

        sealed class DeferredTestScope : IDisposable
        {
            readonly ShadowQuality m_PrevShadows;
            readonly int m_PrevCascades;
            readonly float m_PrevDist;
            readonly ShadowResolution m_PrevRes;
            readonly ShadowmaskMode m_PrevShadowmaskMode;
            readonly BuiltinShaderMode m_PrevShadingMode;
            readonly BuiltinShaderMode m_PrevReflMode;
            readonly Shader m_PrevShadingShader;
            readonly Shader m_PrevReflShader;
            readonly Func<string, string> m_PrevPassCall;
            readonly List<Object> m_Owned = new List<Object>();
            readonly List<CommandBuffer> m_Buffers = new List<CommandBuffer>();

            internal readonly Shader DeferredShadingShader;
            internal readonly Shader DeferredReflectionsShader;

            internal DeferredTestScope(bool registerBuiltinShaders = true)
            {
                FrameBuilder.EnsureRegistered();
                m_PrevShadows = QualitySettings.shadows;
                m_PrevCascades = QualitySettings.shadowCascades;
                m_PrevDist = QualitySettings.shadowDistance;
                m_PrevRes = QualitySettings.shadowResolution;
                m_PrevShadowmaskMode = QualitySettings.shadowmaskMode;
                m_PrevShadingMode = GraphicsSettings.GetShaderMode(BuiltinShaderType.DeferredShading);
                m_PrevReflMode = GraphicsSettings.GetShaderMode(BuiltinShaderType.DeferredReflections);
                m_PrevShadingShader = GraphicsSettings.GetCustomShader(BuiltinShaderType.DeferredShading);
                m_PrevReflShader = GraphicsSettings.GetCustomShader(BuiltinShaderType.DeferredReflections);
                m_PrevPassCall = ShaderPassInfo.s_CallForTests;

                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = CreateDeferredPassResolver();

                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowCascades = 2;
                QualitySettings.shadowDistance = 60f;
                QualitySettings.shadowResolution = ShadowResolution.Medium;

                if (registerBuiltinShaders)
                {
                    DeferredShadingShader = Own(CreateInternalDeferredShader("DeferredZeroAllocTest/InternalShading"));
                    DeferredReflectionsShader = Own(CreateInternalDeferredShader("DeferredZeroAllocTest/InternalReflections"));
                    GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredShading, DeferredShadingShader);
                    GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredShading, BuiltinShaderMode.UseCustom);
                    GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredReflections, DeferredReflectionsShader);
                    GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredReflections, BuiltinShaderMode.UseCustom);
                }
            }

            internal T Own<T>(T obj) where T : Object
            {
                m_Owned.Add(obj);
                return obj;
            }

            internal CommandBuffer OwnBuffer(CommandBuffer cb)
            {
                m_Buffers.Add(cb);
                return cb;
            }

            public void Dispose()
            {
                for (int i = m_Buffers.Count - 1; i >= 0; i--) m_Buffers[i].Dispose();
                GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredShading, m_PrevShadingShader);
                GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredShading, m_PrevShadingMode);
                GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredReflections, m_PrevReflShader);
                GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredReflections, m_PrevReflMode);
                QualitySettings.shadows = m_PrevShadows;
                QualitySettings.shadowCascades = m_PrevCascades;
                QualitySettings.shadowDistance = m_PrevDist;
                QualitySettings.shadowResolution = m_PrevRes;
                QualitySettings.shadowmaskMode = m_PrevShadowmaskMode;
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = m_PrevPassCall;
                for (int i = m_Owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(m_Owned[i]);
                GfxStream.Flush();
            }
        }

        static byte[] GlobalFloatPattern(string propName, float value)
        {
            uint strId = GfxStream.InternPropertyIdForNative(Shader.PropertyToID(propName));
            byte[] pattern = new byte[10];
            pattern[0] = 7; // GfxStream.GlobalOp
            BitConverter.TryWriteBytes(pattern.AsSpan(1, 4), strId);
            pattern[5] = GfxStream.FloatKind;
            BitConverter.TryWriteBytes(pattern.AsSpan(6, 4), value);
            return pattern;
        }

        static byte[] KeywordPattern(string keyword, bool enabled)
        {
            uint strId = GfxStream.InternStringForNative(keyword);
            byte[] pattern = new byte[6];
            pattern[0] = 8; // GfxStream.KeywordOp
            BitConverter.TryWriteBytes(pattern.AsSpan(1, 4), strId);
            pattern[5] = enabled ? (byte)1 : (byte)0;
            return pattern;
        }

        static byte[] GlobalTexturePattern(string name)
        {
            uint strId = GfxStream.InternPropertyIdForNative(Shader.PropertyToID(name));
            byte[] pattern = new byte[6];
            pattern[0] = 7; // GfxStream.GlobalOp
            BitConverter.TryWriteBytes(pattern.AsSpan(1, 4), strId);
            pattern[5] = GfxStream.TextureKind;
            return pattern;
        }

        static int IndexOfPattern(byte[] haystack, byte[] needle, int startIndex = 0)
        {
            if (needle.Length == 0 || startIndex > haystack.Length - needle.Length) return -1;
            for (int i = startIndex; i <= haystack.Length - needle.Length; i++)
            {
                int j = 0;
                while (j < needle.Length && haystack[i + j] == needle[j]) j++;
                if (j == needle.Length) return i;
            }
            return -1;
        }

        static int IndexOfDrawMeshAndMaterial(byte[] stream, ulong meshHandle, ulong matHandle, int startIndex = 0)
        {
            byte[] pattern = new byte[21];
            pattern[0] = 9; // GfxStream.DrawOp
            BitConverter.TryWriteBytes(pattern.AsSpan(1, 8), meshHandle);
            BitConverter.TryWriteBytes(pattern.AsSpan(9, 4), 0); // submesh 0
            BitConverter.TryWriteBytes(pattern.AsSpan(13, 8), matHandle);
            return IndexOfPattern(stream, pattern, startIndex);
        }

        static int IndexOfPropVector4(byte[] stream, string propName, Vector4 value, int startIndex = 0)
        {
            uint strId = GfxStream.InternPropertyIdForNative(Shader.PropertyToID(propName));
            byte[] pattern = new byte[21];
            BitConverter.TryWriteBytes(pattern.AsSpan(0, 4), strId);
            pattern[4] = GfxStream.VectorKind;
            BitConverter.TryWriteBytes(pattern.AsSpan(5, 4), value.x);
            BitConverter.TryWriteBytes(pattern.AsSpan(9, 4), value.y);
            BitConverter.TryWriteBytes(pattern.AsSpan(13, 4), value.z);
            BitConverter.TryWriteBytes(pattern.AsSpan(17, 4), value.w);
            return IndexOfPattern(stream, pattern, startIndex);
        }

        static int IndexOfPropTexture(byte[] stream, string propName, ulong texHandle, int startIndex = 0)
        {
            uint strId = GfxStream.InternPropertyIdForNative(Shader.PropertyToID(propName));
            byte[] pattern = new byte[13];
            BitConverter.TryWriteBytes(pattern.AsSpan(0, 4), strId);
            pattern[4] = GfxStream.TextureKind;
            BitConverter.TryWriteBytes(pattern.AsSpan(5, 8), texHandle);
            return IndexOfPattern(stream, pattern, startIndex);
        }

        [Theory]
        [InlineData(0)]
        [InlineData(1)]
        [InlineData(64)]
        public void DeferredCamera_Probes_SteadyState_ZeroAlloc(int probeCount)
        {
            using var scope = new DeferredTestScope();
            var mesh = scope.Own(CreateUnitCubeMesh());
            var deferredShader = scope.Own(CreateDeferredShader("DeferredZeroAllocTest/DeferredLit"));
            var forwardShader = scope.Own(CreateForwardOnlyShader("DeferredZeroAllocTest/ForwardOnly", "Geometry"));
            var transShader = scope.Own(CreateForwardOnlyShader("DeferredZeroAllocTest/ForwardOnlyTrans", "Transparent"));
            var deferredMat = scope.Own(new Material(deferredShader));
            var forwardMat = scope.Own(new Material(forwardShader));
            var transMat = scope.Own(new Material(transShader) { renderQueue = 3000 });

            var rt = scope.Own(new RenderTexture(128, 128, 24, RenderTextureFormat.ARGBHalf));
            rt.Create();

            var camGo = scope.Own(new GameObject("DeferredCam"));
            camGo.transform.position = new Vector3(0f, 4f, -14f);
            camGo.transform.rotation = Quaternion.Euler(12f, 0f, 0f);
            var cam = camGo.AddComponent<Camera>();
            cam.renderingPath = RenderingPath.DeferredShading;
            cam.allowHDR = true;
            cam.targetTexture = rt;
            Assert.Equal(RenderingPath.DeferredShading, cam.actualRenderingPath);

            var dirGo = scope.Own(new GameObject("DirLight"));
            dirGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);
            var dirLight = dirGo.AddComponent<Light>();
            dirLight.type = LightType.Directional;
            dirLight.shadows = LightShadows.Soft;
            dirLight.intensity = 1.1f;

            var ptGo = scope.Own(new GameObject("PointLight"));
            ptGo.transform.position = new Vector3(2f, 3f, 2f);
            var ptLight = ptGo.AddComponent<Light>();
            ptLight.type = LightType.Point;
            ptLight.range = 15f;
            ptLight.intensity = 1.3f;

            var spotGo = scope.Own(new GameObject("SpotLight"));
            spotGo.transform.position = new Vector3(-3f, 5f, -2f);
            spotGo.transform.rotation = Quaternion.Euler(35f, 15f, 0f);
            var spotLight = spotGo.AddComponent<Light>();
            spotLight.type = LightType.Spot;
            spotLight.range = 20f;
            spotLight.spotAngle = 50f;
            spotLight.intensity = 1.2f;

            for (int i = 0; i < 16; i++)
            {
                var go = scope.Own(new GameObject($"Obj_{i}"));
                go.transform.position = new Vector3((i % 4 - 1.5f) * 2.5f, 0.5f, (i / 4) * 2.5f);
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = i < 10 ? deferredMat : (i < 13 ? forwardMat : transMat);
            }

            var sharedCube = scope.Own(new Cubemap(16, TextureFormat.RGBA32, false));
            sharedCube.Apply(false, false);
            for (int i = 0; i < probeCount; i++)
            {
                var pGo = scope.Own(new GameObject($"Probe_{i}"));
                pGo.transform.position = new Vector3((i % 8 - 3.5f) * 3f, 1.5f, (i / 8) * 3f);
                var probe = pGo.AddComponent<ReflectionProbe>();
                probe.mode = ReflectionProbeMode.Custom;
                probe.customBakedTexture = sharedCube;
                probe.size = new Vector3(6f + (i % 4), 6f, 6f);
                probe.importance = i % 5;
                probe.boxProjection = (i & 1) == 0;
                probe.blendDistance = 1f + (i % 3) * 0.5f;
            }

            // Advance frame past customBakedTexture assignment frame and warm up.
            Time.s_FrameCount++;
            for (int w = 0; w < 6; w++)
            {
                ReflectionProbe.BeginFrame();
                cam.Render();
                GfxStream.Flush();
            }

            const int Frames = 20;
            var sw = Stopwatch.StartNew();
            long b0 = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < Frames; f++)
            {
                ReflectionProbe.BeginFrame();
                cam.Render();
                GfxStream.Flush();
            }
            long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
            sw.Stop();

            m_Output.WriteLine($"[Deferred probes={probeCount}] totalAlloc={allocBytes} B over {Frames} frames ({(double)allocBytes / Frames:F1} B/frame), cpu={sw.Elapsed.TotalMilliseconds / Frames:F3} ms/frame");
            Assert.Equal(0L, allocBytes);
        }

        [Fact]
        public void DeferredTwoCameras_HdrAndLdr_ShadowsShadowmaskOrderEvents_AndZeroAlloc()
        {
            using var scope = new DeferredTestScope();
            QualitySettings.shadowmaskMode = ShadowmaskMode.Shadowmask;

            var meshA = scope.Own(CreateUnitCubeMesh());
            var meshB = scope.Own(CreateUnitCubeMesh());
            var meshFwdA = scope.Own(CreateUnitCubeMesh());
            var meshFwdB = scope.Own(CreateUnitCubeMesh());

            var deferredShader = scope.Own(CreateDeferredShader("DeferredZeroAllocTest/DeferredLitOrder"));
            var forwardShader = scope.Own(CreateForwardOnlyShader("DeferredZeroAllocTest/ForwardOnlyOrder", "Geometry"));
            var defMatA = scope.Own(new Material(deferredShader) { renderQueue = 2000 });
            var defMatB = scope.Own(new Material(deferredShader) { renderQueue = 2010 });
            var fwdMatA = scope.Own(new Material(forwardShader) { renderQueue = 2005 });
            var fwdMatB = scope.Own(new Material(forwardShader) { renderQueue = 2015 });

            var rtHdr = scope.Own(new RenderTexture(64, 64, 24, RenderTextureFormat.ARGBHalf));
            rtHdr.Create();
            var rtLdr = scope.Own(new RenderTexture(64, 64, 24, RenderTextureFormat.ARGB32));
            rtLdr.Create();

            var hdrCamGo = scope.Own(new GameObject("HdrDeferredCam"));
            hdrCamGo.transform.position = new Vector3(0f, 2f, -10f);
            var hdrCam = hdrCamGo.AddComponent<Camera>();
            hdrCam.renderingPath = RenderingPath.DeferredShading;
            hdrCam.allowHDR = true;
            hdrCam.targetTexture = rtHdr;

            var ldrCamGo = scope.Own(new GameObject("LdrDeferredCam"));
            ldrCamGo.transform.position = new Vector3(0f, 2f, -10f);
            var ldrCam = ldrCamGo.AddComponent<Camera>();
            ldrCam.renderingPath = RenderingPath.DeferredShading;
            ldrCam.allowHDR = false;
            ldrCam.targetTexture = rtLdr;

            var dirGo = scope.Own(new GameObject("MixedShadowmaskDir"));
            dirGo.transform.rotation = Quaternion.Euler(45f, -20f, 0f);
            var dirLight = dirGo.AddComponent<Light>();
            dirLight.type = LightType.Directional;
            dirLight.shadows = LightShadows.Hard;
            dirLight.lightmapBakeType = LightmapBakeType.Mixed;
            dirLight.bakingOutput = new LightBakingOutput
            {
                isBaked = true,
                lightmapBakeType = LightmapBakeType.Mixed,
                mixedLightingMode = MixedLightingMode.Shadowmask,
                occlusionMaskChannel = 0,
                probeOcclusionLightIndex = 0,
            };

            var ptGo = scope.Own(new GameObject("ExtraPoint"));
            ptGo.transform.position = new Vector3(0f, 2f, 2f);
            var ptLight = ptGo.AddComponent<Light>();
            ptLight.type = LightType.Point;
            ptLight.range = 18f;

            // Interleaved render queues: defA(2000), fwdA(2005), defB(2010), fwdB(2015).
            // Deferred must preserve relative order: defA then defB in G-buffer, fwdA then fwdB in ForwardOpaque.
            void Spawn(string name, Vector3 pos, Mesh m, Material mat)
            {
                var go = scope.Own(new GameObject(name));
                go.transform.position = pos;
                go.AddComponent<MeshFilter>().sharedMesh = m;
                go.AddComponent<MeshRenderer>().sharedMaterial = mat;
            }
            Spawn("DefA", new Vector3(-2f, 0f, 2f), meshA, defMatA);
            Spawn("FwdA", new Vector3(-1f, 0f, 3f), meshFwdA, fwdMatA);
            Spawn("DefB", new Vector3(1f, 0f, 4f), meshB, defMatB);
            Spawn("FwdB", new Vector3(2f, 0f, 5f), meshFwdB, fwdMatB);

            var sharedCube = scope.Own(new Cubemap(16, TextureFormat.RGBA32, false));
            sharedCube.Apply(false, false);
            var pGo = scope.Own(new GameObject("OrderProbe"));
            pGo.transform.position = new Vector3(0f, 1f, 2f);
            var probe = pGo.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Custom;
            probe.customBakedTexture = sharedCube;
            probe.size = new Vector3(12f, 12f, 12f);

            const string markerPropName = "_DeferredOrderEventMarker";
            int markerProp = Shader.PropertyToID(markerPropName);
            CameraEvent[] expectedEvents =
            {
                CameraEvent.BeforeGBuffer,
                CameraEvent.AfterGBuffer,
                CameraEvent.BeforeReflections,
                CameraEvent.AfterReflections,
                CameraEvent.BeforeLighting,
                CameraEvent.AfterLighting,
                CameraEvent.BeforeFinalPass,
                CameraEvent.AfterFinalPass,
                CameraEvent.BeforeForwardOpaque,
                CameraEvent.AfterForwardOpaque,
            };
            for (int i = 0; i < expectedEvents.Length; i++)
            {
                var cb = scope.OwnBuffer(new CommandBuffer { name = $"Evt_{expectedEvents[i]}" });
                cb.SetGlobalFloat(markerProp, 100f + i);
                ldrCam.AddCommandBuffer(expectedEvents[i], cb);
            }

            Time.s_FrameCount++;
            for (int w = 0; w < 5; w++)
            {
                ReflectionProbe.BeginFrame();
                hdrCam.Render();
                ldrCam.Render();
                GfxStream.Flush();
            }

            // Capture LDR camera stream and verify events, object order, and shadowmask state.
            // Resolve stream-local string IDs before GfxStream.Flush() resets the string table.
            ReflectionProbe.BeginFrame();
            GfxStream.Flush();
            int start = GfxStream.RecordedLength;
            ldrCam.Render();
            byte[] ldrBytes = GfxStream.CopyForTests(start);

            int[] evtPos = new int[expectedEvents.Length];
            for (int i = 0; i < expectedEvents.Length; i++)
            {
                evtPos[i] = IndexOfPattern(ldrBytes, GlobalFloatPattern(markerPropName, 100f + i));
                Assert.True(evtPos[i] >= 0, $"Missing CameraEvent {expectedEvents[i]} in LDR deferred stream");
                if (i > 0)
                    Assert.True(evtPos[i] > evtPos[i - 1], $"CameraEvent {expectedEvents[i]} out of order after {expectedEvents[i - 1]}");
            }

            int posDefA = IndexOfDrawMeshAndMaterial(ldrBytes, meshA.Sync(), defMatA.Sync(profileDraw: false), evtPos[0]);
            int posDefB = IndexOfDrawMeshAndMaterial(ldrBytes, meshB.Sync(), defMatB.Sync(profileDraw: false), evtPos[0]);
            int posFwdA = IndexOfDrawMeshAndMaterial(ldrBytes, meshFwdA.Sync(), fwdMatA.Sync(profileDraw: false), evtPos[8]);
            int posFwdB = IndexOfDrawMeshAndMaterial(ldrBytes, meshFwdB.Sync(), fwdMatB.Sync(profileDraw: false), evtPos[8]);

            Assert.True(posDefA > evtPos[0] && posDefA < evtPos[1], "DefA must draw between BeforeGBuffer and AfterGBuffer");
            Assert.True(posDefB > posDefA && posDefB < evtPos[1], "DefB must draw after DefA inside GBuffer pass");
            Assert.True(posFwdA > evtPos[8] && posFwdA < evtPos[9], "FwdA must draw between BeforeForwardOpaque and AfterForwardOpaque");
            Assert.True(posFwdB > posFwdA && posFwdB < evtPos[9], "FwdB must draw after FwdA inside ForwardOpaque pass");

            // Shadowmask rules: 5th G-buffer texture + SHADOWS_SHADOWMASK + LIGHTMAP_SHADOW_MIXING.
            Assert.True(IndexOfPattern(ldrBytes, GlobalTexturePattern("_CameraGBufferTexture4")) >= 0, "Expected _CameraGBufferTexture4 for shadowmask");
            Assert.True(IndexOfPattern(ldrBytes, KeywordPattern("SHADOWS_SHADOWMASK", true)) >= 0, "Expected SHADOWS_SHADOWMASK enabled");
            Assert.True(IndexOfPattern(ldrBytes, KeywordPattern("LIGHTMAP_SHADOW_MIXING", true)) >= 0, "Expected LIGHTMAP_SHADOW_MIXING enabled");
            GfxStream.Flush();

            // Steady-state zero allocation across both HDR + LDR deferred cameras.
            const int Frames = 16;
            long b0 = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < Frames; f++)
            {
                ReflectionProbe.BeginFrame();
                hdrCam.Render();
                ldrCam.Render();
                GfxStream.Flush();
            }
            long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
            m_Output.WriteLine($"[TwoCameras HDR+LDR Shadowmask] totalAlloc={allocBytes} B over {Frames} frames ({(double)allocBytes / Frames:F1} B/frame)");
            Assert.Equal(0L, allocBytes);

            // Control: switching directional light to realtime suppresses shadowmask target & keywords.
            dirLight.lightmapBakeType = LightmapBakeType.Realtime;
            dirLight.bakingOutput = default;
            GfxStream.Flush();
            int ctrlStart = GfxStream.RecordedLength;
            ldrCam.Render();
            byte[] ctrlBytes = GfxStream.CopyForTests(ctrlStart);
            Assert.Equal(-1, IndexOfPattern(ctrlBytes, GlobalTexturePattern("_CameraGBufferTexture4")));
            Assert.Equal(-1, IndexOfPattern(ctrlBytes, KeywordPattern("LIGHTMAP_SHADOW_MIXING", true)));
            GfxStream.Flush();
        }

        [Fact]
        public void DeferredCamera_MissingShaders_ZeroAllocAndSafe()
        {
            using var scope = new DeferredTestScope(registerBuiltinShaders: false);
            GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredShading, null);
            GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredShading, BuiltinShaderMode.Disabled);
            GraphicsSettings.SetCustomShader(BuiltinShaderType.DeferredReflections, null);
            GraphicsSettings.SetShaderMode(BuiltinShaderType.DeferredReflections, BuiltinShaderMode.Disabled);

            var mesh = scope.Own(CreateUnitCubeMesh());
            var deferredShader = scope.Own(CreateDeferredShader("DeferredZeroAllocTest/DeferredLitMissing"));
            var deferredMat = scope.Own(new Material(deferredShader));
            var rt = scope.Own(new RenderTexture(64, 64, 24, RenderTextureFormat.ARGB32));
            rt.Create();

            var camGo = scope.Own(new GameObject("MissingShaderDeferredCam"));
            camGo.transform.position = new Vector3(0f, 1f, -6f);
            var cam = camGo.AddComponent<Camera>();
            cam.renderingPath = RenderingPath.DeferredShading;
            cam.allowHDR = false;
            cam.targetTexture = rt;

            var objGo = scope.Own(new GameObject("MissingShaderObj"));
            objGo.transform.position = new Vector3(0f, 0f, 2f);
            objGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            objGo.AddComponent<MeshRenderer>().sharedMaterial = deferredMat;

            for (int w = 0; w < 5; w++)
            {
                cam.Render();
                GfxStream.Flush();
            }

            const int Frames = 16;
            long b0 = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < Frames; f++)
            {
                cam.Render();
                GfxStream.Flush();
            }
            long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
            m_Output.WriteLine($"[MissingShaders] totalAlloc={allocBytes} B over {Frames} frames ({(double)allocBytes / Frames:F1} B/frame)");
            Assert.Equal(0L, allocBytes);
        }

        sealed class NestedDeferredTrigger : MonoBehaviour
        {
            internal Camera NestedCamera;
            internal int PreRenderCount;

            void OnPreRender()
            {
                PreRenderCount++;
                NestedCamera?.Render();
            }
        }

        [Fact]
        public void DeferredCamera_NestedCameraRender_PreservesOuterDrawsAndZeroAlloc()
        {
            using var scope = new DeferredTestScope();
            const int OuterLayer = 8;
            const int InnerLayer = 9;

            var outerDefMesh = scope.Own(CreateUnitCubeMesh());
            var outerFwdMesh = scope.Own(CreateUnitCubeMesh());
            var innerDefMesh = scope.Own(CreateUnitCubeMesh());

            var deferredShader = scope.Own(CreateDeferredShader("DeferredZeroAllocTest/DeferredLitNested"));
            var forwardShader = scope.Own(CreateForwardOnlyShader("DeferredZeroAllocTest/ForwardOnlyNested", "Geometry"));
            var outerDefMat = scope.Own(new Material(deferredShader));
            var outerFwdMat = scope.Own(new Material(forwardShader));
            var innerDefMat = scope.Own(new Material(deferredShader));

            var outerRt = scope.Own(new RenderTexture(64, 64, 24, RenderTextureFormat.ARGBHalf));
            outerRt.Create();
            var innerRt = scope.Own(new RenderTexture(64, 64, 24, RenderTextureFormat.ARGB32));
            innerRt.Create();

            var innerCamGo = scope.Own(new GameObject("InnerDeferredCam"));
            innerCamGo.transform.position = new Vector3(0f, 1f, -8f);
            var innerCam = innerCamGo.AddComponent<Camera>();
            innerCam.renderingPath = RenderingPath.DeferredShading;
            innerCam.allowHDR = false;
            innerCam.cullingMask = 1 << InnerLayer;
            innerCam.targetTexture = innerRt;

            var outerCamGo = scope.Own(new GameObject("OuterDeferredCam"));
            outerCamGo.transform.position = new Vector3(0f, 1f, -8f);
            var outerCam = outerCamGo.AddComponent<Camera>();
            outerCam.renderingPath = RenderingPath.DeferredShading;
            outerCam.allowHDR = true;
            outerCam.cullingMask = 1 << OuterLayer;
            outerCam.targetTexture = outerRt;
            var trigger = outerCamGo.AddComponent<NestedDeferredTrigger>();
            trigger.NestedCamera = innerCam;

            var outerObjDef = scope.Own(new GameObject("OuterDefObj") { layer = OuterLayer });
            outerObjDef.transform.position = new Vector3(-1f, 0f, 2f);
            outerObjDef.AddComponent<MeshFilter>().sharedMesh = outerDefMesh;
            outerObjDef.AddComponent<MeshRenderer>().sharedMaterial = outerDefMat;

            var outerObjFwd = scope.Own(new GameObject("OuterFwdObj") { layer = OuterLayer });
            outerObjFwd.transform.position = new Vector3(1f, 0f, 3f);
            outerObjFwd.AddComponent<MeshFilter>().sharedMesh = outerFwdMesh;
            outerObjFwd.AddComponent<MeshRenderer>().sharedMaterial = outerFwdMat;

            var innerObjDef = scope.Own(new GameObject("InnerDefObj") { layer = InnerLayer });
            innerObjDef.transform.position = new Vector3(0f, 0f, 2f);
            innerObjDef.AddComponent<MeshFilter>().sharedMesh = innerDefMesh;
            innerObjDef.AddComponent<MeshRenderer>().sharedMaterial = innerDefMat;

            var outerLightGo = scope.Own(new GameObject("OuterLight"));
            outerLightGo.transform.position = new Vector3(0f, 3f, 2f);
            var outerLight = outerLightGo.AddComponent<Light>();
            outerLight.type = LightType.Point;
            outerLight.range = 15f;
            outerLight.cullingMask = 1 << OuterLayer;

            var innerLightGo = scope.Own(new GameObject("InnerLight"));
            innerLightGo.transform.position = new Vector3(0f, 3f, 2f);
            var innerLight = innerLightGo.AddComponent<Light>();
            innerLight.type = LightType.Point;
            innerLight.range = 15f;
            innerLight.cullingMask = 1 << InnerLayer;

            var sharedCube = scope.Own(new Cubemap(16, TextureFormat.RGBA32, false));
            sharedCube.Apply(false, false);
            var pGo = scope.Own(new GameObject("NestedProbe"));
            pGo.transform.position = new Vector3(0f, 1f, 2f);
            var probe = pGo.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Custom;
            probe.customBakedTexture = sharedCube;
            probe.size = new Vector3(10f, 10f, 10f);

            const string markerPropName = "_NestedDeferredMarker";
            int markerProp = Shader.PropertyToID(markerPropName);
            var innerEndCb = scope.OwnBuffer(new CommandBuffer { name = "InnerEnd" });
            innerEndCb.SetGlobalFloat(markerProp, 1f);
            innerCam.AddCommandBuffer(CameraEvent.AfterFinalPass, innerEndCb);

            var outerGbufCb = scope.OwnBuffer(new CommandBuffer { name = "OuterBeforeGBuf" });
            outerGbufCb.SetGlobalFloat(markerProp, 2f);
            outerCam.AddCommandBuffer(CameraEvent.BeforeGBuffer, outerGbufCb);

            Time.s_FrameCount++;
            for (int w = 0; w < 5; w++)
            {
                ReflectionProbe.BeginFrame();
                outerCam.Render();
                GfxStream.Flush();
            }

            // Capture stream: inner camera completes during Outer.OnPreRender, then outer camera
            // must STILL draw both its own deferred object and its own forward-only opaque object!
            ReflectionProbe.BeginFrame();
            GfxStream.Flush();
            int start = GfxStream.RecordedLength;
            outerCam.Render();
            byte[] stream = GfxStream.CopyForTests(start);

            int posInnerDraw = IndexOfDrawMeshAndMaterial(stream, innerDefMesh.Sync(), innerDefMat.Sync(profileDraw: false));
            int posInnerEnd = IndexOfPattern(stream, GlobalFloatPattern(markerPropName, 1f));
            int posOuterStart = IndexOfPattern(stream, GlobalFloatPattern(markerPropName, 2f));
            int posOuterDef = IndexOfDrawMeshAndMaterial(stream, outerDefMesh.Sync(), outerDefMat.Sync(profileDraw: false), posOuterStart >= 0 ? posOuterStart : 0);
            int posOuterFwd = IndexOfDrawMeshAndMaterial(stream, outerFwdMesh.Sync(), outerFwdMat.Sync(profileDraw: false), posOuterStart >= 0 ? posOuterStart : 0);
            GfxStream.Flush();

            Assert.True(posInnerDraw >= 0 && posInnerEnd > posInnerDraw, "Inner camera must render cleanly inside OnPreRender");
            Assert.True(posOuterStart > posInnerEnd, "Outer camera G-buffer must start after nested camera finishes");
            Assert.True(posOuterDef > posOuterStart, "Outer deferred object must not be clobbered by nested Camera.Render()");
            Assert.True(posOuterFwd > posOuterDef, "Outer forward-only opaque object must not be clobbered by nested Camera.Render()");

            const int Frames = 16;
            long b0 = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < Frames; f++)
            {
                ReflectionProbe.BeginFrame();
                outerCam.Render();
                GfxStream.Flush();
            }
            long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
            m_Output.WriteLine($"[NestedDeferred] totalAlloc={allocBytes} B over {Frames} frames ({(double)allocBytes / Frames:F1} B/frame)");
            Assert.Equal(0L, allocBytes);
        }

        [Fact]
        public void DeferredReflections_ConsecutiveProbes_EmitDistinctTypedProperties()
        {
            using var scope = new DeferredTestScope();
            var rt = scope.Own(new RenderTexture(32, 32, 24, RenderTextureFormat.ARGBHalf));
            rt.Create();

            var camGo = scope.Own(new GameObject("ProbePropCam"));
            camGo.transform.position = new Vector3(0f, 1f, -6f);
            var cam = camGo.AddComponent<Camera>();
            cam.renderingPath = RenderingPath.DeferredShading;
            cam.allowHDR = true;
            cam.targetTexture = rt;

            var cubeA = scope.Own(new Cubemap(8, TextureFormat.RGBA32, false));
            cubeA.Apply(false, false);
            var cubeB = scope.Own(new Cubemap(8, TextureFormat.RGBA32, false));
            cubeB.Apply(false, false);

            var pGoA = scope.Own(new GameObject("ProbeA"));
            pGoA.transform.position = new Vector3(-2f, 1f, 3f);
            var probeA = pGoA.AddComponent<ReflectionProbe>();
            probeA.mode = ReflectionProbeMode.Custom;
            probeA.customBakedTexture = cubeA;
            probeA.size = new Vector3(10f, 8f, 6f);
            probeA.importance = 1;
            probeA.boxProjection = true;
            probeA.blendDistance = 1.25f;

            var pGoB = scope.Own(new GameObject("ProbeB"));
            pGoB.transform.position = new Vector3(4f, 2f, -1f);
            var probeB = pGoB.AddComponent<ReflectionProbe>();
            probeB.mode = ReflectionProbeMode.Custom;
            probeB.customBakedTexture = cubeB;
            probeB.size = new Vector3(4f, 4f, 4f);
            probeB.importance = 5;
            probeB.boxProjection = false;
            probeB.blendDistance = 2.75f;

            Time.s_FrameCount++;
            ReflectionProbe.BeginFrame();
            cam.Render();
            GfxStream.Flush();

            // Capture second render (all handles & shaders already synced).
            ReflectionProbe.BeginFrame();
            int start = GfxStream.RecordedLength;
            cam.Render();
            byte[] stream = GfxStream.CopyForTests(start);

            // ProbeA (importance 1) must be drawn before ProbeB (importance 5) with distinct property payloads.
            ulong handleA = TextureHandles.Of(cubeA);
            ulong handleB = TextureHandles.Of(cubeB);
            int posTexA = IndexOfPropTexture(stream, "unity_SpecCube0", handleA);
            int posTexB = IndexOfPropTexture(stream, "unity_SpecCube0", handleB);
            Assert.True(posTexA >= 0, "Expected ProbeA cubemap in deferred reflection draw");
            Assert.True(posTexB > posTexA, "Expected ProbeB (higher importance) to draw after ProbeA");

            int posMinA = IndexOfPropVector4(stream, "unity_SpecCube0_BoxMin", new Vector4(-7f, -3f, 0f, 1f), posTexA);
            int posPosA = IndexOfPropVector4(stream, "unity_SpecCube0_ProbePosition", new Vector4(-2f, 1f, 3f, 1f), posTexA);
            int posBlendA = IndexOfPropVector4(stream, "unity_SpecCube1_ProbePosition", new Vector4(0f, 0f, 0f, 1.25f), posTexA);
            Assert.True(posMinA > posTexA && posMinA < posTexB, "ProbeA BoxMin missing or aliased");
            Assert.True(posPosA > posTexA && posPosA < posTexB, "ProbeA ProbePosition (boxProjection=1) missing or aliased");
            Assert.True(posBlendA > posTexA && posBlendA < posTexB, "ProbeA BlendDistance missing or aliased");

            int posMinB = IndexOfPropVector4(stream, "unity_SpecCube0_BoxMin", new Vector4(2f, 0f, -3f, 1f), posTexB);
            int posPosB = IndexOfPropVector4(stream, "unity_SpecCube0_ProbePosition", new Vector4(4f, 2f, -1f, 0f), posTexB);
            int posBlendB = IndexOfPropVector4(stream, "unity_SpecCube1_ProbePosition", new Vector4(0f, 0f, 0f, 2.75f), posTexB);
            Assert.True(posMinB > posTexB, "ProbeB BoxMin missing or aliased");
            Assert.True(posPosB > posTexB, "ProbeB ProbePosition (boxProjection=0) missing or aliased");
            Assert.True(posBlendB > posTexB, "ProbeB BlendDistance missing or aliased");
            GfxStream.Flush();
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference Probe, WeakReference Cube, WeakReference Light, WeakReference Cam)
            RenderDeferredAndDestroyReturnWeakRefs()
        {
            using var scope = new DeferredTestScope();
            var rt = scope.Own(new RenderTexture(32, 32, 24, RenderTextureFormat.ARGBHalf));
            rt.Create();
            var camGo = scope.Own(new GameObject("GcDeferredCam"));
            var cam = camGo.AddComponent<Camera>();
            cam.renderingPath = RenderingPath.DeferredShading;
            cam.allowHDR = true;
            cam.targetTexture = rt;

            var lightGo = scope.Own(new GameObject("GcDeferredLight"));
            var light = lightGo.AddComponent<Light>();
            light.type = LightType.Point;
            light.range = 10f;

            var cube = scope.Own(new Cubemap(8, TextureFormat.RGBA32, false));
            cube.Apply(false, false);
            var probeGo = scope.Own(new GameObject("GcDeferredProbe"));
            var probe = probeGo.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Custom;
            probe.customBakedTexture = cube;

            Time.s_FrameCount++;
            ReflectionProbe.BeginFrame();
            cam.Render();
            GfxStream.Flush();

            var refs = (new WeakReference(probe), new WeakReference(cube), new WeakReference(light), new WeakReference(cam));
            scope.Dispose();
            Destruction.BeginDelivery();
            Destruction.DeliverRequested();
            Destruction.RunDelayed();
            Destruction.FlushEndOfFrame();
            FrameBuilder.ClearDomainState();
            CanvasSystem.ClearDomainState();
            GfxStream.Flush();
            return refs;
        }

        [Fact]
        public void DeferredStaticPools_DoNotRetainDestroyedObjects_GcLivenessControl()
        {
            var refs = RenderDeferredAndDestroyReturnWeakRefs();
            for (int i = 0; i < 4; i++)
            {
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
            }
            Assert.False(refs.Probe.IsAlive, "ReflectionProbe retained by deferred scratch pool");
            Assert.False(refs.Cube.IsAlive, "Cubemap retained by deferred reflection property buffer");
            Assert.False(refs.Light.IsAlive, "Light retained by deferred scratch pool");
            Assert.False(refs.Cam.IsAlive, "Camera retained by deferred scratch pool");
        }

        static float Upper3x3Det(in Matrix4x4 m) =>
            m.m00 * (m.m11 * m.m22 - m.m12 * m.m21)
            - m.m01 * (m.m10 * m.m22 - m.m12 * m.m20)
            + m.m02 * (m.m10 * m.m21 - m.m11 * m.m20);

        static List<(ulong Material, int Pass, Matrix4x4 Model, byte Flags, bool CullOffOverride)>
            ReadDeferredDrawOps(ReadOnlySpan<byte> buf)
        {
            var draws = new List<(ulong, int, Matrix4x4, byte, bool)>();
            bool cullOff = false;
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
                    case 7: pos = SkipProp(buf, pos); break; // GlobalOp
                    case 8: pos += 5; break; // KeywordOp
                    case 9: // DrawOp
                    {
                        ulong mat = BitConverter.ToUInt64(buf.Slice(pos + 12, 8));
                        int pass = BitConverter.ToInt32(buf.Slice(pos + 20, 4));
                        var m = new Matrix4x4();
                        int mPos = pos + 24;
                        for (int i = 0; i < 16; i++)
                            m[i] = BitConverter.ToSingle(buf.Slice(mPos + i * 4, 4));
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
                            for (uint i = 0; i < n; i++) pos = SkipProp(buf, pos);
                        }
                        draws.Add((mat, pass, m, flags, cullOff));
                        break;
                    }
                    case 10: pos += 56; break; // CopyTextureOp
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
                        if (has != 0)
                        {
                            uint mask = BitConverter.ToUInt32(buf.Slice(pos, 4));
                            byte cull = buf[pos + 11];
                            cullOff = (mask & 16u) != 0 && cull == (byte)CullMode.Off;
                            pos += 35;
                        }
                        else
                        {
                            cullOff = false;
                        }
                        break;
                    }
                    case 19: pos += 1; break; // ColorSpaceOp
                    case 20: pos += 1; break; // AnisotropyOp
                    case 21: // SetTargetsOp
                    {
                        uint count = BitConverter.ToUInt32(buf.Slice(pos, 4));
                        pos += 4 + (int)count * 8 + 16;
                        break;
                    }
                    case 29: pos += 16; break; // CopyDepthOp
                    case 33: pos += 16; break; // ResolveTextureOp
                    case 35: pos += 8; break; // ScreenStandInOp
                    case 38: pos += 16; break; // ResolveFramebufferOp
                    case 39: pos += 4; break; // MipmapLimitOp
                    case 40: pos += 10; break; // ShadowSamplingModeOp
                    case 41: pos += 4; break; // DefaultRenderingLayerOp
                    case 44: // DefineStringOp
                    {
                        uint len = BitConverter.ToUInt32(buf.Slice(pos + 4, 4));
                        pos += 8 + (int)len;
                        break;
                    }
                    default:
                        throw new InvalidOperationException($"Unhandled GfxStream opcode {op} at offset {pos - 1}");
                }
            }
            return draws;
        }

        static int SkipProp(ReadOnlySpan<byte> buf, int pos)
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
                _ => throw new InvalidOperationException($"Unknown prop kind {kind}"),
            };
        }

        [Fact]
        public void DeferredFullscreenQuads_UseRawWindingAndDisableCullingForReflections_WhenCameraLooksAwayFromOrigin()
        {
            using var scope = new DeferredTestScope();
            var rt = scope.Own(new RenderTexture(32, 32, 24, RenderTextureFormat.ARGBHalf));
            rt.Create();

            // Place the camera off-origin looking away from (0,0,0) so det(upper3x3((P * V)^-1)) < 0.
            var camGo = scope.Own(new GameObject("AwayOriginDeferredCam"));
            camGo.transform.position = new Vector3(-15.4f, 2.5f, 10.0f);
            camGo.transform.rotation = Quaternion.Euler(33f, 225f, 0f);
            var cam = camGo.AddComponent<Camera>();
            cam.renderingPath = RenderingPath.DeferredShading;
            cam.allowHDR = true;
            cam.depthTextureMode = DepthTextureMode.MotionVectors;
            cam.targetTexture = rt;

            var dirGo = scope.Own(new GameObject("AwayOriginDirLight"));
            dirGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
            var dirLight = dirGo.AddComponent<Light>();
            dirLight.type = LightType.Directional;
            dirLight.shadows = LightShadows.None;

            var cube = scope.Own(new Cubemap(8, TextureFormat.RGBA32, false));
            cube.Apply(false, false);
            var probeGo = scope.Own(new GameObject("AwayOriginProbe"));
            probeGo.transform.position = camGo.transform.position;
            var probe = probeGo.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Custom;
            probe.customBakedTexture = cube;
            probe.size = new Vector3(40f, 40f, 40f);

            var invVp = (GL.GetGPUProjectionMatrix(cam.projectionMatrix, true) * cam.worldToCameraMatrix).inverseDoublePrecision;
            Assert.True(Upper3x3Det(invVp) < 0f, $"Test setup must produce det(upper3x3((P*V)^-1)) < 0, got {Upper3x3Det(invVp)}");

            Time.s_FrameCount++;
            ReflectionProbe.BeginFrame();
            cam.Render();
            GfxStream.Flush();

            ReflectionProbe.BeginFrame();
            int start = GfxStream.RecordedLength;
            cam.Render();
            byte[] stream = GfxStream.CopyForTests(start);
            GfxStream.Flush();

            var draws = ReadDeferredDrawOps(stream);
            int negDetQuads = 0;
            int reflCullOffDraws = 0;
            foreach (var d in draws)
            {
                if (Upper3x3Det(d.Model) < -1e-4f)
                {
                    negDetQuads++;
                    Assert.True((d.Flags & 2) != 0,
                        $"Clip-space fullscreen quad with negative upper-3x3 determinant (pass={d.Pass}) must set rawWinding flag");
                    if (d.CullOffOverride)
                        reflCullOffDraws++;
                }
            }

            // At least reflection Pass 0 (probe), reflection Pass 1 (add), directional light View quad,
            // and camera MotionVectors quad all use (P * V)^-1 with negative upper-3x3 determinant.
            Assert.True(negDetQuads >= 3, $"Expected >=3 negative-determinant fullscreen quad draws, got {negDetQuads}");
            Assert.True(reflCullOffDraws >= 2, $"Expected reflection Pass 0 and Pass 1 to disable culling, got {reflCullOffDraws}");
        }
    }
}
