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
    public sealed class ManagedFrameBuilderZeroAllocTests
    {
        readonly ITestOutputHelper m_Output;

        public ManagedFrameBuilderZeroAllocTests(ITestOutputHelper output) => m_Output = output;

        sealed class InnerShadowCameraObserver : MonoBehaviour
        {
            internal int PostRenderCount;
            internal bool ObservedShadowCasters;
            internal RenderTexture ObservedDepth;
            internal RenderTexture ObservedShadowMask;

            void OnPostRender()
            {
                PostRenderCount++;
                ObservedShadowCasters = FrameBuilder.CollectedCastersForTests.Count > 0;
                ObservedDepth = FrameBuilder.CameraDepthForTests;
                ObservedShadowMask = FrameBuilder.ScreenShadowMaskForTests;
            }
        }

        sealed class NestedShadowCameraTrigger : MonoBehaviour
        {
            internal Camera NestedCamera;
            internal int PostRenderCount;
            internal int NestedTriggerCount;
            internal RenderTexture OuterDepthBefore;
            internal RenderTexture OuterDepthAfter;
            internal RenderTexture OuterShadowMaskBefore;
            internal RenderTexture OuterShadowMaskAfter;
            internal bool OuterHasScreenShadowsBefore;
            internal bool OuterHasScreenShadowsAfter;
            internal int OuterCastersBefore;
            internal int OuterCastersAfter;
            internal byte[] LastNestedStreamBytes;

            void OnPostRender()
            {
                PostRenderCount++;
                if (NestedCamera != null)
                {
                    NestedTriggerCount++;
                    OuterDepthBefore = FrameBuilder.CameraDepthForTests;
                    OuterShadowMaskBefore = FrameBuilder.ScreenShadowMaskForTests;
                    OuterHasScreenShadowsBefore = FrameBuilder.HasScreenShadowsForTests;
                    OuterCastersBefore = FrameBuilder.CollectedCastersForTests.Count;

                    int streamStart = GfxStream.RecordedLength;
                    uint epochStart = GfxStream.CurrentStreamEpoch;
                    NestedCamera.Render();
                    int sliceStart = GfxStream.CurrentStreamEpoch == epochStart ? streamStart : 0;
                    LastNestedStreamBytes = GfxStream.CopyForTests(sliceStart);

                    OuterDepthAfter = FrameBuilder.CameraDepthForTests;
                    OuterShadowMaskAfter = FrameBuilder.ScreenShadowMaskForTests;
                    OuterHasScreenShadowsAfter = FrameBuilder.HasScreenShadowsForTests;
                    OuterCastersAfter = FrameBuilder.CollectedCastersForTests.Count;
                }
            }
        }

        static int LastIndexOfBytes(byte[] haystack, byte[] needle)
        {
            if (needle.Length == 0 || haystack.Length < needle.Length) return -1;
            for (int i = haystack.Length - needle.Length; i >= 0; i--)
            {
                int j = 0;
                while (j < needle.Length && haystack[i + j] == needle[j]) j++;
                if (j == needle.Length) return i;
            }
            return -1;
        }

        static Mesh CreateUnitCubeMesh()
        {
            var mesh = new Mesh { name = "ZeroAllocCube" };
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

        static Shader CreateShadowedShader(string name, string queue)
        {
            return UnityEditor.ShaderUtil.CreateShaderAsset(
                $"Shader \"{name}\" {{ " +
                $"Properties {{ _Color (\"Color\", Color) = (1,1,1,1) _Gloss (\"Gloss\", Float) = 0.5 _MainTex (\"Tex\", 2D) = \"white\" {{}} }} " +
                $"SubShader {{ Tags {{ \"Queue\"=\"{queue}\" \"RenderType\"=\"Opaque\" }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ForwardBase\" }} }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ForwardAdd\" }} }} " +
                $"Pass {{ Tags {{ \"LightMode\"=\"ShadowCaster\" }} }} }} }}");
        }

        [Fact]
        public void Full3DScene_ShadowsAndMpb_SteadyState_MeasuresAndZeroAlloc()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }

            var prevShadows = QualitySettings.shadows;
            var prevCascades = QualitySettings.shadowCascades;
            var prevDist = QualitySettings.shadowDistance;
            var prevRes = QualitySettings.shadowResolution;
            CommandBuffer camCb = null;
            CommandBuffer lightCb = null;
            try
            {
                FrameBuilder.EnsureRegistered();
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowCascades = 4;
                QualitySettings.shadowDistance = 80f;
                QualitySettings.shadowResolution = ShadowResolution.Medium;

                var mesh = Own(CreateUnitCubeMesh());
                var opaqueShader = Own(CreateShadowedShader("ZeroAllocTest/OpaqueLit", "Geometry"));
                var transShader = Own(CreateShadowedShader("ZeroAllocTest/TransLit", "Transparent"));
                var opaqueMat = Own(new Material(opaqueShader));
                var transMat = Own(new Material(transShader));
                transMat.renderQueue = 3000;
                var rtMain = Own(new RenderTexture(256, 256, 24));
                rtMain.Create();
                var rtMrt0 = Own(new RenderTexture(64, 64, 0));
                rtMrt0.Create();
                var rtMrt1 = Own(new RenderTexture(64, 64, 0));
                rtMrt1.Create();
                var rtDepth = Own(new RenderTexture(64, 64, 24));
                rtDepth.Create();

                var camGo = Own(new GameObject("MainCam"));
                camGo.transform.position = new Vector3(0f, 6f, -18f);
                camGo.transform.rotation = Quaternion.Euler(15f, 0f, 0f);
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rtMain;
                cam.nearClipPlane = 0.3f;
                cam.farClipPlane = 120f;
                cam.depthTextureMode = DepthTextureMode.Depth;

                // Directional light with 4 cascades + LightEvent CommandBuffer
                var dirGo = Own(new GameObject("DirLight"));
                dirGo.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
                var dirLight = dirGo.AddComponent<Light>();
                dirLight.type = LightType.Directional;
                dirLight.shadows = LightShadows.Soft;
                dirLight.intensity = 1.2f;
                lightCb = new CommandBuffer { name = "LightShadowEvent" };
                int lightEventProp = Shader.PropertyToID("_ZeroAlloc_LightEventVal");
                lightCb.SetGlobalFloat(lightEventProp, 1f);
                dirLight.AddCommandBuffer(LightEvent.AfterShadowMap, lightCb);

                // Spot light with shadows
                var spotGo = Own(new GameObject("SpotLight"));
                spotGo.transform.position = new Vector3(-6f, 8f, -4f);
                spotGo.transform.rotation = Quaternion.Euler(45f, 25f, 0f);
                var spotLight = spotGo.AddComponent<Light>();
                spotLight.type = LightType.Spot;
                spotLight.shadows = LightShadows.Hard;
                spotLight.range = 30f;
                spotLight.spotAngle = 60f;
                spotLight.intensity = 1.5f;

                // Point light with shadows
                var pointGo = Own(new GameObject("PointLight"));
                pointGo.transform.position = new Vector3(5f, 4f, 2f);
                var pointLight = pointGo.AddComponent<Light>();
                pointLight.type = LightType.Point;
                pointLight.shadows = LightShadows.Hard;
                pointLight.range = 25f;
                pointLight.intensity = 1.2f;

                // 120 MeshRenderers: 96 opaque + 24 transparent, half with MaterialPropertyBlocks
                int colorId = Shader.PropertyToID("_Color");
                int glossId = Shader.PropertyToID("_Gloss");
                int matId = Shader.PropertyToID("_ZeroAlloc_CustomMat");
                int vecId = Shader.PropertyToID("_ZeroAlloc_CustomVec");
                var dynamicRenderers = new List<MeshRenderer>(24);
                var sharedMpb = new MaterialPropertyBlock();
                for (int i = 0; i < 120; i++)
                {
                    var go = Own(new GameObject($"Cube_{i}"));
                    int gx = i % 12;
                    int gz = i / 12;
                    go.transform.position = new Vector3((gx - 5.5f) * 2.2f, 0.5f + (i % 3) * 0.4f, gz * 2.2f);
                    var mf = go.AddComponent<MeshFilter>();
                    mf.sharedMesh = mesh;
                    var mr = go.AddComponent<MeshRenderer>();
                    bool transparent = i >= 96;
                    mr.sharedMaterial = transparent ? transMat : opaqueMat;
                    mr.shadowCastingMode = transparent ? ShadowCastingMode.Off : ShadowCastingMode.On;
                    mr.receiveShadows = true;
                    if (i % 2 == 0)
                    {
                        sharedMpb.Clear();
                        sharedMpb.SetColor(colorId, new Color((i % 10) * 0.1f, 0.5f, 0.8f, 1f));
                        sharedMpb.SetFloat(glossId, 0.25f + (i % 5) * 0.1f);
                        mr.SetPropertyBlock(sharedMpb);
                        if (dynamicRenderers.Count < 24)
                            dynamicRenderers.Add(mr);
                    }
                }

                // Per-frame CommandBuffer on camera
                camCb = new CommandBuffer { name = "PerFrameOverlay" };
                cam.AddCommandBuffer(CameraEvent.AfterForwardOpaque, camCb);
                int tempRtId = Shader.PropertyToID("_ZeroAlloc_TempRT");
                int globalFloatId = Shader.PropertyToID("_ZeroAlloc_GlobalF");
                int globalVecId = Shader.PropertyToID("_ZeroAlloc_GlobalV");
                int globalMatId = Shader.PropertyToID("_ZeroAlloc_GlobalM");
                var mrtIds = new RenderTargetIdentifier[] { new RenderTargetIdentifier(rtMrt0), new RenderTargetIdentifier(rtMrt1) };
                var depthId = new RenderTargetIdentifier(rtDepth);
                var mainId = new RenderTargetIdentifier(rtMain);
                var drawMeshMpb = new MaterialPropertyBlock();
                var drawRendererTarget = dynamicRenderers[0];
                var idMatrix = Matrix4x4.identity;

                void RunOneFrame(int step)
                {
                    float phase = (step % 60) * 0.05f;
                    // Update dynamic MPBs on 8 renderers each frame
                    for (int i = 0; i < 8; i++)
                    {
                        sharedMpb.Clear();
                        sharedMpb.SetColor(colorId, new Color(0.2f + phase * 0.1f, 0.4f, 0.6f, 1f));
                        sharedMpb.SetFloat(glossId, 0.3f + phase * 0.05f);
                        sharedMpb.SetVector(vecId, new Vector4(phase, 1f, 2f, 3f));
                        dynamicRenderers[i].SetPropertyBlock(sharedMpb);
                    }
                    // Also call SetPropertyBlock with unchanged values on 4 renderers
                    for (int i = 8; i < 12; i++)
                    {
                        dynamicRenderers[i].GetPropertyBlock(sharedMpb);
                        dynamicRenderers[i].SetPropertyBlock(sharedMpb);
                    }
                    // Record per-frame CommandBuffer
                    camCb.Clear();
                    camCb.SetGlobalFloat(globalFloatId, phase);
                    camCb.SetGlobalVector(globalVecId, new Vector4(phase, 0.5f, 1f, 1f));
                    camCb.SetGlobalMatrix(globalMatId, idMatrix);
                    camCb.GetTemporaryRT(tempRtId, 64, 64, 0, FilterMode.Bilinear);
                    camCb.SetRenderTarget(mrtIds, depthId);
                    camCb.ClearRenderTarget(true, true, Color.black);
                    camCb.SetRenderTarget(mainId);
                    drawMeshMpb.Clear();
                    drawMeshMpb.SetFloat(glossId, phase);
                    drawMeshMpb.SetColor(colorId, new Color(1f, phase * 0.1f, 0.5f, 1f));
                    drawMeshMpb.SetMatrix(matId, idMatrix);
                    camCb.DrawMesh(mesh, idMatrix, opaqueMat, 0, 0, drawMeshMpb);
                    camCb.DrawRenderer(drawRendererTarget, opaqueMat, 0, 0);
                    camCb.Blit(mainId, new RenderTargetIdentifier(tempRtId), new Vector2(0.5f, 0.5f), new Vector2(0.25f, 0.25f));
                    camCb.ReleaseTemporaryRT(tempRtId);

                    cam.Render();
                    GfxStream.Flush();
                }

                // Warmup
                for (int w = 0; w < 6; w++) RunOneFrame(w);

                const int Frames = 30;
                var sw = Stopwatch.StartNew();
                long b0 = GC.GetAllocatedBytesForCurrentThread();
                for (int f = 0; f < Frames; f++) RunOneFrame(f + 10);
                long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
                sw.Stop();

                double bytesPerFrame = (double)allocBytes / Frames;
                double msPerFrame = sw.Elapsed.TotalMilliseconds / Frames;
                m_Output.WriteLine($"[Full3DScene] totalAlloc={allocBytes} B over {Frames} frames ({bytesPerFrame:F1} B/frame), cpu={msPerFrame:F3} ms/frame");
                Assert.Equal(0L, allocBytes);
            }
            finally
            {
                camCb?.Dispose();
                lightCb?.Dispose();
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowDistance = prevDist;
                QualitySettings.shadowResolution = prevRes;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void CommandBuffer_MutatedMpb_Mrt_Blit_DrawRenderer_SteadyState_MeasuresAndZeroAlloc()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            using var cb = new CommandBuffer { name = "ZeroAllocCmdBuf" };
            try
            {
                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/CmdBuf", "Geometry"));
                var mat = Own(new Material(shader));
                var rt0 = Own(new RenderTexture(64, 64, 0)); rt0.Create();
                var rt1 = Own(new RenderTexture(64, 64, 0)); rt1.Create();
                var rtDepth = Own(new RenderTexture(64, 64, 24)); rtDepth.Create();
                var go = Own(new GameObject("CmdBufRenderer"));
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;

                int fId = Shader.PropertyToID("_ZeroAlloc_F");
                int vId = Shader.PropertyToID("_ZeroAlloc_V");
                int cId = Shader.PropertyToID("_ZeroAlloc_C");
                int mId = Shader.PropertyToID("_ZeroAlloc_M");
                int tId = Shader.PropertyToID("_ZeroAlloc_T");
                int faId = Shader.PropertyToID("_ZeroAlloc_FA");
                int vaId = Shader.PropertyToID("_ZeroAlloc_VA");
                int maId = Shader.PropertyToID("_ZeroAlloc_MA");
                int tmpId = Shader.PropertyToID("_ZeroAlloc_TmpRT");

                var floatList = new List<float> { 1f, 2f, 3f, 4f };
                var vecList = new List<Vector4> { Vector4.one, Vector4.zero };
                var matList = new List<Matrix4x4> { Matrix4x4.identity, Matrix4x4.Translate(Vector3.one) };
                var mrtIds = new RenderTargetIdentifier[] { new RenderTargetIdentifier(rt0), new RenderTargetIdentifier(rt1) };
                var depthId = new RenderTargetIdentifier(rtDepth);
                var rt0Id = new RenderTargetIdentifier(rt0);
                var rt1Id = new RenderTargetIdentifier(rt1);
                var mpb = new MaterialPropertyBlock();
                var rendererMpb = new MaterialPropertyBlock();
                var idMat = Matrix4x4.identity;

                void Step(int i)
                {
                    float v = (i % 100) * 0.01f;
                    rendererMpb.Clear();
                    rendererMpb.SetFloat(fId, v);
                    rendererMpb.SetColor(cId, new Color(v, 0.5f, 1f, 1f));
                    mr.SetPropertyBlock(rendererMpb);

                    mpb.Clear();
                    mpb.SetFloat(fId, v + 1f);
                    mpb.SetColor(cId, new Color(0.2f, v, 0.8f, 1f));
                    mpb.SetVector(vId, new Vector4(v, 1f, 2f, 3f));
                    mpb.SetMatrix(mId, idMat);

                    cb.Clear();
                    cb.SetGlobalFloat(fId, v);
                    cb.SetGlobalVector(vId, new Vector4(v, 2f, 3f, 4f));
                    cb.SetGlobalMatrix(mId, idMat);
                    cb.SetGlobalTexture(tId, rt0Id);
                    cb.SetGlobalFloatArray(faId, floatList);
                    cb.SetGlobalVectorArray(vaId, vecList);
                    cb.SetGlobalMatrixArray(maId, matList);
                    cb.GetTemporaryRT(tmpId, 32, 32, 0);
                    cb.SetRenderTarget(mrtIds, depthId);
                    cb.ClearRenderTarget(true, true, Color.black);
                    cb.SetRenderTarget(rt0Id);
                    cb.DrawMesh(mesh, idMat, mat, 0, 0, mpb);
                    cb.DrawRenderer(mr, mat, 0, 0);
                    cb.Blit(rt0Id, rt1Id, new Vector2(0.5f, 0.5f), new Vector2(0.1f, 0.2f));
                    cb.ReleaseTemporaryRT(tmpId);
                    Graphics.ExecuteCommandBuffer(cb);
                    GfxStream.Flush();
                }

                for (int w = 0; w < 10; w++) Step(w);

                const int Iters = 100;
                var sw = Stopwatch.StartNew();
                long b0 = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < Iters; i++) Step(i + 20);
                long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
                sw.Stop();

                m_Output.WriteLine($"[CommandBuffer] totalAlloc={allocBytes} B over {Iters} iters ({(double)allocBytes / Iters:F1} B/iter), cpu={sw.Elapsed.TotalMilliseconds / Iters:F4} ms/iter");
                Assert.Equal(0L, allocBytes);
            }
            finally
            {
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void MaterialAndPropertyBlock_SteadyState_MeasuresAndZeroAlloc()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            try
            {
                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/MatMpb", "Geometry"));
                var mat = Own(new Material(shader));
                var tex = Own(new Texture2D(4, 4));
                var go = Own(new GameObject("MatMpbRenderer"));
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;

                int cId = Shader.PropertyToID("_Color");
                int fId = Shader.PropertyToID("_Gloss");
                int vId = Shader.PropertyToID("_ZeroAlloc_Vec");
                int mId = Shader.PropertyToID("_ZeroAlloc_Mat");
                int tId = Shader.PropertyToID("_MainTex");
                int faId = Shader.PropertyToID("_ZeroAlloc_FA");
                int vaId = Shader.PropertyToID("_ZeroAlloc_VA");
                var floatArr = new float[] { 1f, 2f, 3f, 4f };
                var vecArr = new Vector4[] { Vector4.one, Vector4.zero };
                var matList = new List<Material>(4);
                var mpb = new MaterialPropertyBlock();
                var mpbOut = new MaterialPropertyBlock();
                var idMat = Matrix4x4.identity;

                void Step(int i)
                {
                    float v = (i % 100) * 0.01f;
                    mat.SetColor(cId, new Color(v, 0.5f, 0.25f, 1f));
                    mat.SetFloat(fId, v);
                    mat.SetVector(vId, new Vector4(v, 1f, 2f, 3f));
                    mat.SetMatrix(mId, idMat);
                    mat.SetTexture(tId, tex);
                    mat.Sync(profileDraw: false);

                    mpb.Clear();
                    mpb.SetColor(cId, new Color(0.5f, v, 0.25f, 1f));
                    mpb.SetFloat(fId, v);
                    mpb.SetVector(vId, new Vector4(1f, v, 2f, 3f));
                    mpb.SetMatrix(mId, idMat);
                    mpb.SetTexture(tId, tex);
                    mpb.SetFloatArray(faId, floatArr);
                    mpb.SetVectorArray(vaId, vecArr);
                    mr.SetPropertyBlock(mpb);
                    mr.GetPropertyBlock(mpbOut);
                    mr.GetSharedMaterials(matList);
                    // Unchanged re-assign
                    mr.SetPropertyBlock(mpb);
                }

                for (int w = 0; w < 10; w++) Step(w);

                const int Iters = 200;
                var sw = Stopwatch.StartNew();
                long b0 = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < Iters; i++) Step(i + 20);
                long allocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
                sw.Stop();

                m_Output.WriteLine($"[Material+MPB] totalAlloc={allocBytes} B over {Iters} iters ({(double)allocBytes / Iters:F1} B/iter), cpu={sw.Elapsed.TotalMilliseconds / Iters:F4} ms/iter");
                Assert.Equal(0L, allocBytes);
            }
            finally
            {
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
            }
        }

        [Fact]
        public void MaterialAndPropertyBlock_MutationInvalidation_AndCommandBufferSnapshotIsolation_Control()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            using var cb = new CommandBuffer { name = "SnapshotControl" };
            try
            {
                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/ControlMat", "Geometry"));
                var mat = Own(new Material(shader));
                var go = Own(new GameObject("ControlRenderer"));
                go.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = go.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;

                int fId = Shader.PropertyToID("_Gloss");
                int vId = Shader.PropertyToID("_ControlVec");
                int faId = Shader.PropertyToID("_ControlFA");
                int vaId = Shader.PropertyToID("_ControlVA");
                int maId = Shader.PropertyToID("_ControlMA");

                var mpb = new MaterialPropertyBlock();
                mpb.SetFloat(fId, 0.25f);
                mpb.SetVector(vId, new Vector4(1f, 2f, 3f, 4f));
                mpb.SetFloatArray(faId, new[] { 10f, 20f, 30f });
                mpb.SetVectorArray(vaId, new[] { new Vector4(1f, 0f, 0f, 1f), new Vector4(0f, 1f, 0f, 1f) });
                mpb.SetMatrixArray(maId, new[] { Matrix4x4.Translate(new Vector3(1f, 2f, 3f)) });
                mr.SetPropertyBlock(mpb);

                // Mutating caller MPB after SetPropertyBlock must NOT change renderer's copy.
                mpb.SetFloat(fId, 0.99f);
                mpb.SetFloatArray(faId, new[] { 99f, 99f, 99f });
                var readBack = new MaterialPropertyBlock();
                mr.GetPropertyBlock(readBack);
                Assert.Equal(0.25f, readBack.GetFloat(fId));
                Assert.Equal(new[] { 10f, 20f, 30f }, readBack.GetFloatArray(faId));

                // Re-setting mutated MPB must immediately invalidate DrawnMaterial and GetPropertyBlock.
                var drawnBefore = mr.DrawnMaterial(0, mat);
                Assert.Equal(0.25f, drawnBefore.GetFloat(fId));
                mr.SetPropertyBlock(mpb);
                var drawnAfter = mr.DrawnMaterial(0, mat);
                Assert.Equal(0.99f, drawnAfter.GetFloat(fId));
                mr.GetPropertyBlock(readBack);
                Assert.Equal(0.99f, readBack.GetFloat(fId));
                Assert.Equal(new[] { 99f, 99f, 99f }, readBack.GetFloatArray(faId));

                // Control: exposing legacy m_Values prevents Clear()+SetFloatArray from aliasing the exposed array.
                var exposedDict = mpb.m_Values;
                var exposedArr = (float[])exposedDict[faId];
                Assert.Equal(99f, exposedArr[0]);
                mpb.Clear();
                mpb.SetFloatArray(faId, new[] { 7f, 8f, 9f });
                Assert.Equal(99f, exposedArr[0]);
                Assert.Equal(new[] { 7f, 8f, 9f }, mpb.GetFloatArray(faId));

                // Control: Renderer.GetPropertyBlock into a block with exposed m_Values must NOT overwrite the
                // exposed array in place (even when keys and array lengths match).
                mr.GetPropertyBlock(readBack);
                var exposedReadBackArr = (float[])readBack.m_Values[faId];
                Assert.Equal(99f, exposedReadBackArr[0]);
                mr.SetPropertyBlock(mpb); // now renderer holds [7, 8, 9] with identical schema & length
                mr.GetPropertyBlock(readBack);
                Assert.Equal(99f, exposedReadBackArr[0]);
                Assert.Equal(new[] { 7f, 8f, 9f }, readBack.GetFloatArray(faId));

                // Control: null Texture / null ComputeBuffer entries in MaterialPropertyBlock must be skipped
                // (not emitted as handle-0 draw overrides) on CommandBuffer.DrawMesh and CommandBuffer.DrawRenderer,
                // while preserving the companion _HDR decode vector emitted by SetTexture.
                int texId = Shader.PropertyToID("_MainTex");
                int bufId = Shader.PropertyToID("_ControlBuf");
                var realTex = Own(new Texture2D(4, 4));
                var hdrOnlyMpb = new MaterialPropertyBlock();
                hdrOnlyMpb.SetVector(HdrDecode.IdOf(texId), (Vector4)HdrDecode.Of(null));
                var nullRefMpb = new MaterialPropertyBlock();
                nullRefMpb.SetTexture(texId, null);
                nullRefMpb.SetBuffer(bufId, (ComputeBuffer)null);
                var realTexMpb = new MaterialPropertyBlock();
                realTexMpb.SetTexture(texId, realTex);

                using var hdrOnlyMeshCb = new CommandBuffer { name = "HdrOnlyMpbDrawMesh" };
                using var nullMeshCb = new CommandBuffer { name = "NullRefMpbDrawMesh" };
                using var realTexMeshCb = new CommandBuffer { name = "RealTexMpbDrawMesh" };
                hdrOnlyMeshCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, hdrOnlyMpb);
                nullMeshCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, nullRefMpb);
                realTexMeshCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, realTexMpb);

                // Pre-sync mesh, material, and texture so stream captures compare only draw commands.
                mesh.Sync();
                mat.Sync(profileDraw: false);
                TextureHandles.Of(realTex);
                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int sHdrOnlyMesh = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(hdrOnlyMeshCb);
                byte[] hdrOnlyMeshBytes = GfxStream.CopyForTests(sHdrOnlyMesh);

                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int sNullMesh = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(nullMeshCb);
                byte[] nullMeshBytes = GfxStream.CopyForTests(sNullMesh);

                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int sRealTexMesh = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(realTexMeshCb);
                byte[] realTexMeshBytes = GfxStream.CopyForTests(sRealTexMesh);
                GfxStream.Flush();

                Assert.Equal(hdrOnlyMeshBytes, nullMeshBytes);
                Assert.NotEqual(hdrOnlyMeshBytes, realTexMeshBytes);

                // Same control for CommandBuffer.DrawRenderer with renderer MPB containing null texture/buffer.
                using var drawRendererCb = new CommandBuffer { name = "NullRefMpbDrawRenderer" };
                drawRendererCb.DrawRenderer(mr, mat, 0, 0);

                mr.SetPropertyBlock(hdrOnlyMpb);
                GfxStream.InvalidateDrawPropertyReuse();
                int sHdrOnlyRend = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(drawRendererCb);
                byte[] hdrOnlyRendBytes = GfxStream.CopyForTests(sHdrOnlyRend);

                mr.SetPropertyBlock(nullRefMpb);
                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int sNullRend = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(drawRendererCb);
                byte[] nullRendBytes = GfxStream.CopyForTests(sNullRend);

                mr.SetPropertyBlock(realTexMpb);
                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int sRealRend = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(drawRendererCb);
                byte[] realRendBytes = GfxStream.CopyForTests(sRealRend);
                GfxStream.Flush();

                Assert.Equal(hdrOnlyRendBytes, nullRendBytes);
                Assert.NotEqual(hdrOnlyRendBytes, realRendBytes);

                // Control: CommandBuffer.DrawMesh snapshots MPB arrays and scalars so later Clear/mutation
                // does not corrupt the recorded draw snapshot in GfxStream.
                mpb.Clear();
                mpb.SetFloat(fId, 1.5f);
                mpb.SetFloatArray(faId, new[] { 11f, 22f, 33f });
                mpb.SetVectorArray(vaId, new[] { new Vector4(4f, 5f, 6f, 7f) });
                mpb.SetMatrixArray(maId, new[] { Matrix4x4.Scale(new Vector3(2f, 3f, 4f)) });
                cb.Clear();
                cb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, mpb);

                using var refCb = new CommandBuffer { name = "RefSnapshotControl" };
                var refMpb = new MaterialPropertyBlock();
                refMpb.SetFloat(fId, 1.5f);
                refMpb.SetFloatArray(faId, new[] { 11f, 22f, 33f });
                refMpb.SetVectorArray(vaId, new[] { new Vector4(4f, 5f, 6f, 7f) });
                refMpb.SetMatrixArray(maId, new[] { Matrix4x4.Scale(new Vector3(2f, 3f, 4f)) });
                refCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, refMpb);

                // Mutate & clear caller MPB BEFORE executing cb.
                mpb.SetFloat(fId, -42f);
                mpb.SetFloatArray(faId, new[] { -1f, -2f, -3f });
                mpb.SetVectorArray(vaId, new[] { new Vector4(-1f, -2f, -3f, -4f) });
                mpb.SetMatrixArray(maId, new[] { Matrix4x4.zero });
                mpb.Clear();
                mpb.SetFloatArray(faId, new[] { 0f, 0f, 0f });

                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int startActual = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(cb);
                byte[] actualStream = GfxStream.CopyForTests(startActual);

                GfxStream.Flush();
                GfxStream.InvalidateDrawPropertyReuse();
                int startRef = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(refCb);
                byte[] expectedStream = GfxStream.CopyForTests(startRef);
                GfxStream.Flush();

                Assert.NotEmpty(actualStream);
                Assert.Equal(expectedStream, actualStream);

                // Negative control: executing a CommandBuffer recorded with the mutated MPB produces different bytes.
                using var mutatedCb = new CommandBuffer { name = "MutatedSnapshotControl" };
                mutatedCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, mpb);
                GfxStream.InvalidateDrawPropertyReuse();
                int startMutated = GfxStream.RecordedLength;
                Graphics.ExecuteCommandBuffer(mutatedCb);
                byte[] mutatedStream = GfxStream.CopyForTests(startMutated);
                GfxStream.Flush();
                Assert.NotEqual(expectedStream, mutatedStream);

                // Control: Renderer.GetMaterials allocates 0 B in steady-state after initial material ownership.
                var mats = new List<Material>(4);
                mr.GetMaterials(mats);
                Assert.Single(mats);
                long b0 = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 100; i++) mr.GetMaterials(mats);
                Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - b0);
                // Clean up instanced material created by GetMaterials.
                for (int i = 0; i < mats.Count; i++)
                    if (mats[i] != null && !ReferenceEquals(mats[i], mat)) Object.DestroyImmediate(mats[i]);
            }
            finally
            {
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void ShadowCasters_MutationInvalidation_Control()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            var prevShadows = QualitySettings.shadows;
            var prevCascades = QualitySettings.shadowCascades;
            var prevDist = QualitySettings.shadowDistance;
            try
            {
                FrameBuilder.EnsureRegistered();
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowCascades = 4;
                QualitySettings.shadowDistance = 50f;

                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/ShadowCtrl", "Geometry"));
                var mat = Own(new Material(shader));
                var rt = Own(new RenderTexture(128, 128, 24));
                rt.Create();

                var camGo = Own(new GameObject("ShadowCtrlCam"));
                camGo.transform.position = new Vector3(0f, 3f, -10f);
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rt;

                var lightGo = Own(new GameObject("ShadowCtrlDir"));
                lightGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);
                var dirLight = lightGo.AddComponent<Light>();
                dirLight.type = LightType.Directional;
                dirLight.shadows = LightShadows.Hard;

                var casterGo = Own(new GameObject("ShadowCtrlCaster"));
                casterGo.transform.position = Vector3.zero;
                casterGo.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = casterGo.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;
                mr.shadowCastingMode = ShadowCastingMode.On;

                // 1. Casting ON -> collected as shadow caster
                cam.Render();
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, mr));
                GfxStream.Flush();

                // 2. Toggle shadowCastingMode -> Off -> must immediately drop from shadow casters
                mr.shadowCastingMode = ShadowCastingMode.Off;
                cam.Render();
                Assert.DoesNotContain(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, mr));
                GfxStream.Flush();

                // 3. Toggle shadowCastingMode -> TwoSided and move -> must immediately reappear
                mr.shadowCastingMode = ShadowCastingMode.TwoSided;
                casterGo.transform.position = new Vector3(1f, 0.5f, 2f);
                cam.Render();
                Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, mr));
                GfxStream.Flush();
            }
            finally
            {
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowDistance = prevDist;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [Fact]
        public void NestedCameraRender_ShadowsAndTemporaries_ReentrancyControl()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }
            var prevShadows = QualitySettings.shadows;
            var prevCascades = QualitySettings.shadowCascades;
            var prevDist = QualitySettings.shadowDistance;
            var prevCollectorMode = GraphicsSettings.GetShaderMode(BuiltinShaderType.ScreenSpaceShadows);
            var prevCollectorShader = GraphicsSettings.GetCustomShader(BuiltinShaderType.ScreenSpaceShadows);
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            CommandBuffer outerLightCb = null;
            try
            {
                FrameBuilder.EnsureRegistered();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":false},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowCascades = 4;
                QualitySettings.shadowDistance = 60f;

                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/Reentrant", "Geometry"));
                GraphicsSettings.SetCustomShader(BuiltinShaderType.ScreenSpaceShadows, shader);
                GraphicsSettings.SetShaderMode(BuiltinShaderType.ScreenSpaceShadows, BuiltinShaderMode.UseCustom);
                var mat = Own(new Material(shader));
                var outerRt = Own(new RenderTexture(128, 128, 24)); outerRt.Create();
                var innerRt = Own(new RenderTexture(64, 64, 24)); innerRt.Create();

                var lightGo = Own(new GameObject("ReentrantDir"));
                lightGo.transform.rotation = Quaternion.Euler(50f, -20f, 0f);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Soft;
                outerLightCb = new CommandBuffer { name = "ReentrantLightCb" };
                outerLightCb.SetGlobalFloat("_ReentrantLightFlag", 1f);
                light.AddCommandBuffer(LightEvent.AfterShadowMap, outerLightCb);

                var cubeGo = Own(new GameObject("ReentrantCube"));
                cubeGo.transform.position = new Vector3(0f, 0f, 4f);
                cubeGo.AddComponent<MeshFilter>().sharedMesh = mesh;
                var cubeMr = cubeGo.AddComponent<MeshRenderer>();
                cubeMr.sharedMaterial = mat;
                cubeMr.shadowCastingMode = ShadowCastingMode.On;

                var innerCamGo = Own(new GameObject("InnerShadowCam"));
                innerCamGo.transform.position = new Vector3(2f, 2f, -6f);
                var innerCam = innerCamGo.AddComponent<Camera>();
                innerCam.targetTexture = innerRt;
                innerCam.depthTextureMode = DepthTextureMode.Depth;
                var innerObserver = innerCamGo.AddComponent<InnerShadowCameraObserver>();

                var outerCamGo = Own(new GameObject("OuterShadowCam"));
                outerCamGo.transform.position = new Vector3(0f, 2f, -8f);
                var outerCam = outerCamGo.AddComponent<Camera>();
                outerCam.targetTexture = outerRt;
                outerCam.depthTextureMode = DepthTextureMode.Depth;
                var trigger = outerCamGo.AddComponent<NestedShadowCameraTrigger>();
                trigger.NestedCamera = innerCam;

                // Render twice to exercise both first-frame creation and steady-state pooled RT reuse
                // across nested shadowed Camera.Render() invocations triggered while outer depth and
                // shadow temporaries are live (OnPostRender).
                for (int pass = 1; pass <= 2; pass++)
                {
                    outerCam.Render();
                    Assert.Equal(pass, trigger.PostRenderCount);
                    Assert.Equal(pass, trigger.NestedTriggerCount);
                    Assert.Equal(pass, innerObserver.PostRenderCount);
                    Assert.True(innerObserver.ObservedShadowCasters, "Inner camera must collect shadow casters while active");
                    Assert.NotNull(trigger.OuterDepthBefore);
                    Assert.NotNull(innerObserver.ObservedDepth);
                    Assert.NotSame(trigger.OuterDepthBefore, innerObserver.ObservedDepth);
                    Assert.Same(trigger.OuterDepthBefore, trigger.OuterDepthAfter);
                    Assert.Equal(trigger.OuterHasScreenShadowsBefore, trigger.OuterHasScreenShadowsAfter);
                    Assert.Same(trigger.OuterShadowMaskBefore, trigger.OuterShadowMaskAfter);
                    Assert.True(trigger.OuterCastersBefore > 0);
                    Assert.Equal(trigger.OuterCastersBefore, trigger.OuterCastersAfter);
                    Assert.Contains(FrameBuilder.CollectedCastersForTests, d => ReferenceEquals(d.Renderer, cubeMr));

                    // Verify PopShadowCameraState re-binds outer _CameraDepthTexture and _ShadowMapTexture
                    // AFTER inner's ReleaseShadowTemporaries unbinds them. Encode reference packets BEFORE
                    // GfxStream.Flush() so they use the exact same per-flush interned string IDs.
                    ulong outerDepthHandle = TextureHandles.Of(trigger.OuterDepthBefore);
                    Assert.NotEqual(0UL, outerDepthHandle);
                    Assert.True(trigger.OuterHasScreenShadowsBefore, "Outer camera must have active screen shadows");
                    Assert.NotNull(trigger.OuterShadowMaskBefore);
                    ulong outerMaskHandle = TextureHandles.Of(trigger.OuterShadowMaskBefore);
                    Assert.NotEqual(0UL, outerMaskHandle);
                    byte[] nestedBytes = trigger.LastNestedStreamBytes;

                    int startUnbind = GfxStream.RecordedLength;
                    GfxStream.GlobalTexture("_CameraDepthTexture", 0);
                    byte[] unbindDepthPacket = GfxStream.CopyForTests(startUnbind);

                    int startRebind = GfxStream.RecordedLength;
                    GfxStream.GlobalTexture(Shader.PropertyToID("_CameraDepthTexture"), outerDepthHandle);
                    byte[] rebindDepthPacket = GfxStream.CopyForTests(startRebind);

                    int startMaskRebind = GfxStream.RecordedLength;
                    GfxStream.GlobalTexture(Shader.PropertyToID("_ShadowMapTexture"), outerMaskHandle);
                    byte[] rebindMaskPacket = GfxStream.CopyForTests(startMaskRebind);

                    GfxStream.Flush();

                    int unbindPos = LastIndexOfBytes(nestedBytes, unbindDepthPacket);
                    int rebindPos = LastIndexOfBytes(nestedBytes, rebindDepthPacket);
                    int rebindMaskPos = LastIndexOfBytes(nestedBytes, rebindMaskPacket);
                    Assert.True(unbindPos >= 0, "Inner ReleaseShadowTemporaries must unbind _CameraDepthTexture");
                    Assert.True(rebindPos > unbindPos, "PopShadowCameraState must re-bind outer _CameraDepthTexture after inner unbind");
                    Assert.True(rebindMaskPos > unbindPos, "PopShadowCameraState must re-bind outer _ShadowMapTexture after inner shadow pass");
                }
            }
            finally
            {
                outerLightCb?.Dispose();
                GraphicsSettings.SetShaderMode(BuiltinShaderType.ScreenSpaceShadows, prevCollectorMode);
                GraphicsSettings.SetCustomShader(BuiltinShaderType.ScreenSpaceShadows, prevCollectorShader);
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowDistance = prevDist;
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference Go, WeakReference Renderer, WeakReference Material, WeakReference Light, WeakReference CamRt, WeakReference MpbTex, WeakReference Cam, WeakReference Cb)
            CreateRenderDestroyAndReturnWeakRefs()
        {
            FrameBuilder.EnsureRegistered();
            var mesh = CreateUnitCubeMesh();
            var shader = CreateShadowedShader("ZeroAllocTest/GcLeak", "Geometry");
            var mat = new Material(shader);
            var rt = new RenderTexture(64, 64, 24);
            rt.Create();
            var mpbTex = new Texture2D(4, 4);
            var camGo = new GameObject("GcLeakCam");
            camGo.transform.position = new Vector3(0f, 2f, -6f);
            var cam = camGo.AddComponent<Camera>();
            cam.targetTexture = rt;

            var lightGo = new GameObject("GcLeakLight");
            lightGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);
            var light = lightGo.AddComponent<Light>();
            light.type = LightType.Directional;
            light.shadows = LightShadows.Hard;

            var go = new GameObject("GcLeakCube");
            go.AddComponent<MeshFilter>().sharedMesh = mesh;
            var mr = go.AddComponent<MeshRenderer>();
            mr.sharedMaterial = mat;

            var mpb = new MaterialPropertyBlock();
            mpb.SetFloat("_Gloss", 0.5f);
            mpb.SetFloatArray("_GcFA", new[] { 1f, 2f, 3f });
            mpb.SetTexture("_MainTex", mpbTex);
            mr.SetPropertyBlock(mpb);

            var cb = new CommandBuffer { name = "GcLeakCb" };
            cb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, mpb);
            cb.DrawRenderer(mr, mat, 0, 0);
            cam.AddCommandBuffer(CameraEvent.AfterForwardOpaque, cb);

            cam.Render();
            GfxStream.Flush();

            var refs = (
                new WeakReference(go),
                new WeakReference(mr),
                new WeakReference(mat),
                new WeakReference(light),
                new WeakReference(rt),
                new WeakReference(mpbTex),
                new WeakReference(cam),
                new WeakReference(cb));

            cam.RemoveAllCommandBuffers();
            cb.Clear();
            cb.Dispose();
            Object.DestroyImmediate(go);
            Object.DestroyImmediate(lightGo);
            Object.DestroyImmediate(camGo);
            Object.DestroyImmediate(mat);
            Object.DestroyImmediate(mesh);
            Object.DestroyImmediate(shader);
            Object.DestroyImmediate(mpbTex);
            Object.DestroyImmediate(rt);
            Destruction.BeginDelivery();
            Destruction.DeliverRequested();
            Destruction.RunDelayed();
            Destruction.FlushEndOfFrame();
            FrameBuilder.ClearDomainState();
            CanvasSystem.ClearDomainState();
            GfxStream.Flush();
            return refs;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (WeakReference Tex, WeakReference Mat, WeakReference Mesh) RecordAndClearCommandBufferReturnWeakRefs(CommandBuffer reusedCb)
        {
            var mesh = CreateUnitCubeMesh();
            var shader = CreateShadowedShader("ZeroAllocTest/CbClearLeak", "Geometry");
            var mat = new Material(shader);
            var tex = new Texture2D(4, 4);
            var mpb = new MaterialPropertyBlock();
            mpb.SetTexture("_MainTex", tex);
            mpb.SetFloatArray("_CbClearFA", new[] { 1f, 2f, 3f });

            reusedCb.DrawMesh(mesh, Matrix4x4.identity, mat, 0, 0, mpb);
            reusedCb.Clear();

            var refs = (new WeakReference(tex), new WeakReference(mat), new WeakReference(mesh));
            Object.DestroyImmediate(mat);
            Object.DestroyImmediate(mesh);
            Object.DestroyImmediate(shader);
            Object.DestroyImmediate(tex);
            Destruction.BeginDelivery();
            Destruction.DeliverRequested();
            Destruction.RunDelayed();
            Destruction.FlushEndOfFrame();
            return refs;
        }

        [Fact]
        public void StaticPools_DoNotRetainDestroyedObjects_GcLivenessControl()
        {
            var prevShadows = QualitySettings.shadows;
            using var reusedCb = new CommandBuffer { name = "ReusedClearControl" };
            try
            {
                QualitySettings.shadows = ShadowQuality.All;
                var refs = CreateRenderDestroyAndReturnWeakRefs();
                var cbRefs = RecordAndClearCommandBufferReturnWeakRefs(reusedCb);

                for (int i = 0; i < 4; i++)
                {
                    GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
                    GC.WaitForPendingFinalizers();
                }

                Assert.False(refs.Go.IsAlive, "GameObject retained by static pool");
                Assert.False(refs.Renderer.IsAlive, "MeshRenderer retained by static pool");
                Assert.False(refs.Material.IsAlive, "Material retained by static pool");
                Assert.False(refs.Light.IsAlive, "Light retained by static pool");
                Assert.False(refs.Cam.IsAlive, "Camera retained by static pool");
                Assert.False(refs.MpbTex.IsAlive, "MPB Texture retained by static pool");
                Assert.False(refs.CamRt.IsAlive, "RenderTexture retained by static pool");
                Assert.False(refs.Cb.IsAlive, "CommandBuffer retained by static pool");

                Assert.False(cbRefs.Tex.IsAlive, "Texture retained by cleared CommandBuffer.m_PropBuffers");
                Assert.False(cbRefs.Mat.IsAlive, "Material retained by cleared CommandBuffer.m_Commands");
                Assert.False(cbRefs.Mesh.IsAlive, "Mesh retained by cleared CommandBuffer.m_Commands");
            }
            finally
            {
                QualitySettings.shadows = prevShadows;
            }
        }

        [Fact]
        public void ShadowCasters_LightEventDirtyMaterial_ReSyncsBeforeDrawCasters()
        {
            var owned = new List<Object>();
            T Own<T>(T obj) where T : Object { owned.Add(obj); return obj; }

            var prevShadows = QualitySettings.shadows;
            var prevCascades = QualitySettings.shadowCascades;
            var prevDist = QualitySettings.shadowDistance;
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            CommandBuffer beforeShadowCb = null;
            try
            {
                FrameBuilder.EnsureRegistered();
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = name =>
                    "{\"shader\":\"" + name + "\",\"found\":true,\"tags\":{\"RenderType\":\"Opaque\"},\"passes\":["
                    + "{\"name\":\"Forward\",\"tags\":{\"LightMode\":\"ForwardBase\"},\"lighting\":false},"
                    + "{\"name\":\"Shadow\",\"tags\":{\"LightMode\":\"ShadowCaster\"},\"lighting\":false}"
                    + "]}";
                QualitySettings.shadows = ShadowQuality.All;
                QualitySettings.shadowCascades = 2;
                QualitySettings.shadowDistance = 60f;

                var mesh = Own(CreateUnitCubeMesh());
                var shader = Own(CreateShadowedShader("ZeroAllocTest/LightEventDirty", "Geometry"));
                var mat = Own(new Material(shader));
                var rt = Own(new RenderTexture(64, 64, 24)); rt.Create();

                var camGo = Own(new GameObject("DirtyCasterCam"));
                camGo.transform.position = new Vector3(0f, 2f, -6f);
                var cam = camGo.AddComponent<Camera>();
                cam.targetTexture = rt;

                var lightGo = Own(new GameObject("DirtyCasterLight"));
                lightGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);
                var light = lightGo.AddComponent<Light>();
                light.type = LightType.Directional;
                light.shadows = LightShadows.Hard;

                var cubeGo = Own(new GameObject("ShadowsOnlyCube"));
                cubeGo.transform.position = new Vector3(0f, 0f, 3f);
                cubeGo.AddComponent<MeshFilter>().sharedMesh = mesh;
                var mr = cubeGo.AddComponent<MeshRenderer>();
                mr.sharedMaterial = mat;
                // ShadowsOnly ensures ForwardBase never draws or syncs mat; only DrawCasters does.
                mr.shadowCastingMode = ShadowCastingMode.ShadowsOnly;

                beforeShadowCb = new CommandBuffer { name = "DirtyCasterKeyword" };
                var kw = new LocalKeyword(shader, "_SHADOW_LIGHT_EVENT_KW");
                beforeShadowCb.EnableKeyword(mat, in kw);
                light.AddCommandBuffer(LightEvent.BeforeShadowMap, beforeShadowCb);

                // Pre-sync so mat is clean when CollectCasters runs, then dirtied by BeforeShadowMap.
                mat.Sync(profileDraw: false);
                Assert.False(mat.m_Dirty);

                cam.Render();
                GfxStream.Flush();

                Assert.True(mat.IsKeywordEnabled("_SHADOW_LIGHT_EVENT_KW"));
                Assert.False(mat.m_Dirty, "DrawCasters must re-sync caster materials dirtied by LightEvent.BeforeShadowMap");
            }
            finally
            {
                beforeShadowCb?.Dispose();
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowCascades = prevCascades;
                QualitySettings.shadowDistance = prevDist;
                ShaderPassInfo.ResetForTests();
                FrameBuilder.ResetShaderPassCachesForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                for (int i = owned.Count - 1; i >= 0; i--) Object.DestroyImmediate(owned[i]);
                GfxStream.Flush();
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference MaterializeLegacyValuesThenOverwriteViaGetPropertyBlock(MeshRenderer emptyRenderer, MaterialPropertyBlock mpb)
        {
            var oldTex = new Texture2D(4, 4);
            mpb.SetTexture("_MainTex", oldTex);
            // Force materialization of m_LegacyValues while holding oldTex.
            Assert.Same(oldTex, mpb.m_Values[Shader.PropertyToID("_MainTex")]);

            // Overwrite mpb via Renderer.GetPropertyBlock (which routes through Assign).
            emptyRenderer.GetPropertyBlock(mpb);
            Assert.Null(mpb.GetTexture("_MainTex"));

            var weak = new WeakReference(oldTex);
            Object.DestroyImmediate(oldTex);
            Destruction.BeginDelivery();
            Destruction.DeliverRequested();
            Destruction.RunDelayed();
            Destruction.FlushEndOfFrame();
            return weak;
        }

        [Fact]
        public void MaterialPropertyBlock_AssignViaGetPropertyBlock_DoesNotRetainLegacyValuesForGc()
        {
            var go = new GameObject("LegacyValuesGcCube");
            try
            {
                var mr = go.AddComponent<MeshRenderer>();
                var emptyBlock = new MaterialPropertyBlock();
                emptyBlock.SetFloat("_OtherProp", 1f);
                mr.SetPropertyBlock(emptyBlock);

                var reusedMpb = new MaterialPropertyBlock();
                var oldTexRef = MaterializeLegacyValuesThenOverwriteViaGetPropertyBlock(mr, reusedMpb);

                for (int i = 0; i < 4; i++)
                {
                    GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
                    GC.WaitForPendingFinalizers();
                }

                Assert.False(oldTexRef.IsAlive, "Stale m_LegacyValues entry retained Texture2D after GetPropertyBlock/Assign");
                GC.KeepAlive(reusedMpb);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
