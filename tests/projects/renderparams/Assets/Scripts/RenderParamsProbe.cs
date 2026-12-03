using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Measures <see cref="RenderParams.renderingLayerMask"/>, <see cref="RenderParams.rendererPriority"/>,
/// <see cref="RenderParams.motionVectorMode"/>, and <see cref="Graphics.RenderMesh"/>'s
/// <c>prevObjectToWorld</c> across all <c>Graphics.Render*</c> methods in SRP and Built-in RP.
/// Writes <c>values.jsonl</c> into <c>RENDER_PARAMS_OUT</c> and exits.
/// </summary>
public sealed class RenderParamsProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();
    readonly List<GraphicsBuffer> m_Buffers = new List<GraphicsBuffer>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("RenderParamsProbe").AddComponent<RenderParamsProbe>();

    static string Esc(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
    static string F(float v) => float.IsNaN(v) ? "NaN" : float.IsPositiveInfinity(v) ? "Inf" : float.IsNegativeInfinity(v) ? "-Inf" : v.ToString("F4", CultureInfo.InvariantCulture);

    void RecStr(string key, string val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":\"").Append(Esc(val)).Append("\"}\n");

    void RecInt(string key, int val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(val.ToString(CultureInfo.InvariantCulture)).Append("}\n");

    void RecFloat(string key, float val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(F(val)).Append("}\n");

    GraphicsBuffer Own(GraphicsBuffer b) { m_Buffers.Add(b); return b; }

    sealed class ReadMotionPost : MonoBehaviour
    {
        public Material ReadMat;
        public RenderTexture CopyOut;
        void OnRenderImage(RenderTexture src, RenderTexture dst)
        {
            if (ReadMat != null && CopyOut != null)
                Graphics.Blit(src, CopyOut, ReadMat);
            Graphics.Blit(src, dst);
        }
    }

    IEnumerator Start()
    {
        yield return null;

        int exitCode = 0;
        var prevPipeline = GraphicsSettings.defaultRenderPipeline;

        try
        {
            yield return RunAll();
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            var dir = Environment.GetEnvironmentVariable("RENDER_PARAMS_OUT");
            if (!string.IsNullOrEmpty(dir))
            {
                Directory.CreateDirectory(dir);
                File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            }
            else
            {
                Debug.Log(m_Out.ToString());
            }
        }
        finally
        {
            RenderParamsSrpAsset.OnRender = null;
            GraphicsSettings.defaultRenderPipeline = prevPipeline;
            foreach (var b in m_Buffers) b?.Dispose();
            m_Buffers.Clear();
            foreach (var obj in m_Owned)
                if (obj != null) DestroyImmediate(obj);
            m_Owned.Clear();
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(exitCode);
#else
        Application.Quit(exitCode);
#endif
    }

    IEnumerator RunAll()
    {
        // --- 1. RenderParams constructor defaults ---
        var colorShader = Shader.Find("Hidden/RenderParamsColor");
        var procShader = Shader.Find("Hidden/RenderParamsProcedural");
        var builtinMotionShader = Shader.Find("Hidden/RenderParamsMotionBuiltin");
        var readMotionShader = Shader.Find("Hidden/ReadMotionTex");
        var mvShader = Shader.Find("Hidden/RenderParamsMv");
        var noMvShader = Shader.Find("Hidden/RenderParamsNoMv");

        var matNoMv = new Material(noMvShader);
        matNoMv.SetColor("_Color", new Color(1f, 0f, 0f, 1f));
        m_Owned.Add(matNoMv);

        var matMv = new Material(mvShader);
        m_Owned.Add(matMv);
        var matMvInst = new Material(mvShader) { enableInstancing = true };
        m_Owned.Add(matMvInst);
        var matMvDisabled = new Material(mvShader);
        matMvDisabled.SetShaderPassEnabled("MotionVectors", false);
        m_Owned.Add(matMvDisabled);

        var procRedDisabledMv = new Material(procShader);
        procRedDisabledMv.SetColor("_Color", new Color(1f, 0f, 0f, 1f));
        procRedDisabledMv.SetVector("_QuadCenter", new Vector4(0f, 0f, 5f, 0f));
        procRedDisabledMv.SetShaderPassEnabled("MotionVectors", false);
        m_Owned.Add(procRedDisabledMv);

        var matRed = new Material(colorShader) { enableInstancing = true };
        matRed.SetColor("_Color", new Color(1f, 0f, 0f, 1f));
        m_Owned.Add(matRed);

        var matGreen = new Material(colorShader) { enableInstancing = true };
        matGreen.SetColor("_Color", new Color(0f, 1f, 0f, 1f));
        m_Owned.Add(matGreen);

        var matBlue = new Material(colorShader) { enableInstancing = true };
        matBlue.SetColor("_Color", new Color(0f, 0f, 1f, 1f));
        m_Owned.Add(matBlue);

        var matLayer = new Material(colorShader) { enableInstancing = true };
        matLayer.SetFloat("_ShowLayer", 1f);
        m_Owned.Add(matLayer);

        var matDisabledMv = new Material(colorShader) { enableInstancing = true };
        matDisabledMv.SetColor("_Color", new Color(1f, 1f, 0f, 1f));
        matDisabledMv.SetShaderPassEnabled("MotionVectors", false);
        m_Owned.Add(matDisabledMv);

        var procRed = new Material(procShader);
        procRed.SetColor("_Color", new Color(1f, 0f, 0f, 1f));
        procRed.SetVector("_QuadCenter", new Vector4(0f, 0f, 5f, 0f));
        m_Owned.Add(procRed);

        var procGreen = new Material(procShader);
        procGreen.SetColor("_Color", new Color(0f, 1f, 0f, 1f));
        procGreen.SetVector("_QuadCenter", new Vector4(0f, 0f, 5f, 0f));
        m_Owned.Add(procGreen);

        var procLayer = new Material(procShader);
        procLayer.SetFloat("_ShowLayer", 1f);
        procLayer.SetVector("_QuadCenter", new Vector4(0f, 0f, 5f, 0f));
        m_Owned.Add(procLayer);

        var builtinMvMat = new Material(builtinMotionShader);
        m_Owned.Add(builtinMvMat);

        var readMvMat = new Material(readMotionShader);
        m_Owned.Add(readMvMat);

        var defParams = new RenderParams(matRed);
        RecInt("defaults.renderingLayerMask", unchecked((int)defParams.renderingLayerMask));
        RecInt("defaults.rendererPriority", defParams.rendererPriority);
        RecInt("defaults.motionVectorMode", (int)defParams.motionVectorMode);

        // Quad mesh centered at origin, size 2x2 in XY plane.
        var quad = new Mesh { name = "ProbeQuad" };
        m_Owned.Add(quad);
        quad.vertices = new[]
        {
            new Vector3(-1f, -1f, 0f), new Vector3(-1f, 1f, 0f),
            new Vector3(1f, 1f, 0f), new Vector3(1f, -1f, 0f),
        };
        quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        quad.RecalculateBounds();

        // GPU buffers for indirect / indexed methods.
        var idxBuf = Own(new GraphicsBuffer(GraphicsBuffer.Target.Index, 6, sizeof(uint)));
        idxBuf.SetData(new uint[] { 0, 1, 2, 3, 4, 5 });

        var argsNonIdx = Own(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawArgs.size));
        argsNonIdx.SetData(new[] { new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = 6, instanceCount = 1, startVertex = 0, startInstance = 0 } });

        var argsIdx = Own(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        argsIdx.SetData(new[] { new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 6, instanceCount = 1, startIndex = 0, baseVertexIndex = 0, startInstance = 0 } });

        var argsMeshIdx = Own(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        argsMeshIdx.SetData(new[] { new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 6, instanceCount = 1, startIndex = 0, baseVertexIndex = 0, startInstance = 0 } });

        // Camera looking along +Z from origin.
        var camGo = new GameObject("ProbeCamera");
        m_Owned.Add(camGo);
        camGo.transform.position = Vector3.zero;
        camGo.transform.rotation = Quaternion.identity;
        var cam = camGo.AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = 2f;
        cam.nearClipPlane = 0.5f;
        cam.farClipPlane = 20f;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0f, 0f, 0f, 0f);
        cam.allowHDR = true;
        cam.allowMSAA = false;
        cam.renderingPath = RenderingPath.Forward;

        const int Size = 32;
        var rtFloat = new RenderTexture(Size, Size, 24, RenderTextureFormat.ARGBFloat) { antiAliasing = 1 };
        rtFloat.Create();
        m_Owned.Add(rtFloat);
        cam.targetTexture = rtFloat;

        var readTex = new Texture2D(Size, Size, TextureFormat.RGBAFloat, false);
        m_Owned.Add(readTex);

        var quadMat = Matrix4x4.Translate(new Vector3(0f, 0f, 5f));
        var quadBounds = new Bounds(new Vector3(0f, 0f, 5f), new Vector3(2f, 2f, 0.5f));
        var instMatArr = new[] { quadMat };

        Color ReadCenter(RenderTexture src)
        {
            var prev = RenderTexture.active;
            RenderTexture.active = src;
            readTex.ReadPixels(new Rect(0, 0, Size, Size), 0, 0);
            readTex.Apply(false, false);
            RenderTexture.active = prev;
            return readTex.GetPixel(Size / 2, Size / 2);
        }

        string ClassifyRgb(Color c)
        {
            if (c.a < 0.5f) return "none";
            if (c.r > 0.5f && c.g < 0.5f && c.b < 0.5f) return "R";
            if (c.g > 0.5f && c.r < 0.5f && c.b < 0.5f) return "G";
            if (c.b > 0.5f && c.r < 0.5f && c.g < 0.5f) return "B";
            if (c.r > 0.5f && c.g > 0.5f && c.b < 0.5f) return "Y";
            return string.Format(CultureInfo.InvariantCulture, "({0:F2},{1:F2},{2:F2},{3:F2})", c.r, c.g, c.b, c.a);
        }

        int DecodeLayerMask(Color c)
        {
            if (c.a < 0.5f) return -1;
            int r = Mathf.RoundToInt(c.r);
            int g = Mathf.RoundToInt(c.g);
            int b = Mathf.RoundToInt(c.b);
            return r | (g << 8) | (b << 16);
        }

        // Quad mesh baked at z = 5 so identity-matrix RenderMeshPrimitives & RenderMeshIndirect are in view.
        var quadZ5 = new Mesh { name = "ProbeQuadZ5" };
        m_Owned.Add(quadZ5);
        quadZ5.vertices = new[]
        {
            new Vector3(-1f, -1f, 5f), new Vector3(-1f, 1f, 5f),
            new Vector3(1f, 1f, 5f), new Vector3(1f, -1f, 5f),
        };
        quadZ5.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        quadZ5.RecalculateBounds();

        void SubmitMethodPlaced(string method, RenderParams rp, Matrix4x4? prevMatrix = null)
        {
            rp.camera = cam;
            rp.worldBounds = quadBounds;
            switch (method)
            {
                case "RenderMesh":
                    Graphics.RenderMesh(rp, quad, 0, quadMat, prevMatrix);
                    break;
                case "RenderMeshInstanced":
                    Graphics.RenderMeshInstanced(rp, quad, 0, instMatArr, 1, 0);
                    break;
                case "RenderPrimitives":
                    Graphics.RenderPrimitives(rp, MeshTopology.Triangles, 6, 1);
                    break;
                case "RenderMeshPrimitives":
                    Graphics.RenderMeshPrimitives(rp, quadZ5, 0, 1);
                    break;
                case "RenderPrimitivesIndirect":
                    Graphics.RenderPrimitivesIndirect(rp, MeshTopology.Triangles, argsNonIdx, 1, 0);
                    break;
                case "RenderMeshIndirect":
                    Graphics.RenderMeshIndirect(rp, quadZ5, argsMeshIdx, 1, 0);
                    break;
                case "RenderPrimitivesIndexed":
                    Graphics.RenderPrimitivesIndexed(rp, MeshTopology.Triangles, idxBuf, 6, 0, 1);
                    break;
                case "RenderPrimitivesIndexedIndirect":
                    Graphics.RenderPrimitivesIndexedIndirect(rp, MeshTopology.Triangles, idxBuf, argsIdx, 1, 0);
                    break;
            }
        }

        bool IsProc(string method) =>
            method == "RenderPrimitives" || method == "RenderPrimitivesIndirect" ||
            method == "RenderPrimitivesIndexed" || method == "RenderPrimitivesIndexedIndirect";

        var allMethods = new[]
        {
            "RenderMesh", "RenderMeshInstanced", "RenderPrimitives", "RenderMeshPrimitives",
            "RenderPrimitivesIndirect", "RenderMeshIndirect", "RenderPrimitivesIndexed", "RenderPrimitivesIndexedIndirect",
        };

        // --- 2. Built-in RP controls FIRST (before switching to SRP): unity_RenderingLayer, rendererPriority ignored, _CameraMotionVectorsTexture ---
        GraphicsSettings.defaultRenderPipeline = null;
        const uint MaskBit2 = 1u << 2; // 4
        const uint MaskBit5 = 1u << 5; // 32

        // 2a. Built-in unity_RenderingLayer readback for RenderMesh and scene MeshRenderer:
        var builtinLayer = new Material(builtinMotionShader);
        builtinLayer.SetFloat("_ShowLayer", 1f);
        m_Owned.Add(builtinLayer);
        SubmitMethodPlaced("RenderMesh", new RenderParams(builtinLayer) { renderingLayerMask = MaskBit2 | MaskBit5 });
        cam.Render();
        RecInt("builtin.rlm.RenderMesh", DecodeLayerMask(ReadCenter(rtFloat)));

        var builtinSceneGo = new GameObject("BuiltinSceneQuad");
        m_Owned.Add(builtinSceneGo);
        builtinSceneGo.transform.position = new Vector3(0f, 0f, 5f);
        builtinSceneGo.AddComponent<MeshFilter>().sharedMesh = quad;
        var builtinSceneMr = builtinSceneGo.AddComponent<MeshRenderer>();
        builtinSceneMr.sharedMaterial = builtinLayer;
        builtinSceneMr.renderingLayerMask = MaskBit2 | MaskBit5;
        cam.Render();
        RecInt("builtin.rlm.sceneRenderer", DecodeLayerMask(ReadCenter(rtFloat)));
        {
            var cbRlm = new CommandBuffer { name = "BuiltinCmdRlm" };
            cbRlm.SetRenderTarget(rtFloat);
            cbRlm.ClearRenderTarget(true, true, new Color(0f, 0f, 0f, 0f));
            cbRlm.SetViewProjectionMatrices(cam.worldToCameraMatrix, cam.projectionMatrix);
            cbRlm.DrawRenderer(builtinSceneMr, builtinLayer, 0, 0);
            Graphics.ExecuteCommandBuffer(cbRlm);
            cbRlm.Dispose();
            RecInt("builtin.rlm.cmdDrawRenderer", DecodeLayerMask(ReadCenter(rtFloat)));
        }
        {
            var cbMeshRlm = new CommandBuffer { name = "BuiltinCmdMeshRlm" };
            cbMeshRlm.SetRenderTarget(rtFloat);
            cbMeshRlm.ClearRenderTarget(true, true, new Color(0f, 0f, 0f, 0f));
            cbMeshRlm.SetViewProjectionMatrices(cam.worldToCameraMatrix, cam.projectionMatrix);
            cbMeshRlm.DrawMesh(quad, quadMat, builtinLayer, 0, 0);
            Graphics.ExecuteCommandBuffer(cbMeshRlm);
            cbMeshRlm.Dispose();
            RecInt("builtin.rlm.cmdDrawMesh", DecodeLayerMask(ReadCenter(rtFloat)));
        }
        builtinSceneGo.SetActive(false);

        // 2b. Built-in RP ignores RenderParams.rendererPriority (swapping priority does not flip the winner):
        var builtinRed = new Material(builtinMotionShader);
        builtinRed.SetColor("_Color", Color.red);
        m_Owned.Add(builtinRed);
        var builtinGreen = new Material(builtinMotionShader);
        builtinGreen.SetColor("_Color", Color.green);
        m_Owned.Add(builtinGreen);
        SubmitMethodPlaced("RenderMesh", new RenderParams(builtinRed) { rendererPriority = 10 });
        SubmitMethodPlaced("RenderMesh", new RenderParams(builtinGreen) { rendererPriority = -10 });
        cam.Render();
        string bpHigh = ClassifyRgb(ReadCenter(rtFloat));
        SubmitMethodPlaced("RenderMesh", new RenderParams(builtinRed) { rendererPriority = -10 });
        SubmitMethodPlaced("RenderMesh", new RenderParams(builtinGreen) { rendererPriority = 10 });
        cam.Render();
        string bpLow = ClassifyRgb(ReadCenter(rtFloat));
        RecStr("builtin.prio.ignoresPriority", (bpHigh != "none" && bpHigh == bpLow) ? "true" : (bpHigh + "/" + bpLow));

        // 2c. Built-in RP _CameraMotionVectorsTexture (yield between frames so _PreviousVP updates cleanly):
        var mvOut = new RenderTexture(Size, Size, 0, RenderTextureFormat.ARGBFloat) { antiAliasing = 1 };
        mvOut.Create();
        m_Owned.Add(mvOut);
        var post = camGo.AddComponent<ReadMotionPost>();
        post.ReadMat = readMvMat;
        post.CopyOut = mvOut;
        cam.depthTextureMode = DepthTextureMode.Depth | DepthTextureMode.MotionVectors;

        // Prime camera previous VP across a frame boundary at origin.
        cam.Render();
        yield return null;

        string RunBuiltinMv(Action queueDraws)
        {
            queueDraws();
            cam.Render();
            var c = ReadCenter(mvOut);
            return string.Format(CultureInfo.InvariantCulture, "vx={0:F3}|vy={1:F3}", c.r, c.g);
        }

        // Wide quad translated to x = 1.5 so current (1.50), prevTranslated (3.25), and
        // null/identity (0.00) are all distinct and cover the screen center.
        var wideQuad = new Mesh { name = "ProbeWideQuad" };
        m_Owned.Add(wideQuad);
        wideQuad.vertices = new[]
        {
            new Vector3(-4f, -1f, 0f), new Vector3(-4f, 1f, 0f),
            new Vector3(4f, 1f, 0f), new Vector3(4f, -1f, 0f),
        };
        wideQuad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        wideQuad.RecalculateBounds();
        var curShift = Matrix4x4.Translate(new Vector3(1.5f, 0f, 5f));

        void SubmitMvMesh(Material m, MotionVectorGenerationMode mode, Matrix4x4? prevMatrix = null)
        {
            var rp = new RenderParams(m)
            {
                camera = cam,
                worldBounds = new Bounds(new Vector3(1.5f, 0f, 5f), new Vector3(8f, 2f, 0.5f)),
                motionVectorMode = mode,
            };
            Graphics.RenderMesh(rp, wideQuad, 0, curShift, prevMatrix);
        }

        // Camera static: object moved from x=-0.5 to x=0 in ortho size 2 (width 4 -> delta UV = +0.125 in X).
        var prevShiftX = Matrix4x4.Translate(new Vector3(-0.5f, 0f, 5f));
        RecStr("builtin.mv.camera", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Camera })));
        RecStr("builtin.mv.objectWithPrev", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object }, prevShiftX)));
        RecStr("builtin.mv.objectSamePrev", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object }, quadMat)));
        RecStr("builtin.mv.objectNoPrev", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object }, null)));
        RecStr("builtin.mv.objectNoPrevOffOrigin", RunBuiltinMv(() =>
            SubmitMvMesh(builtinMvMat, MotionVectorGenerationMode.Object, null)));
        RecStr("builtin.mv.forceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));

        // Camera moving (+0.5 in X -> delta UV = -0.125 in X for static world points).
        camGo.transform.position = new Vector3(0f, 0f, 0f);
        cam.Render();
        yield return null;
        camGo.transform.position = new Vector3(0.5f, 0f, 0f);
        RecStr("builtin.mvCamMove.camera", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Camera })));
        RecStr("builtin.mvCamMove.forceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));
        RecStr("builtin.mvCamMove.objectNoPrev", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object }, null)));
        RecStr("builtin.mvCamMove.objectNoPrevOffOrigin", RunBuiltinMv(() =>
            SubmitMvMesh(builtinMvMat, MotionVectorGenerationMode.Object, null)));
        RecStr("builtin.mvCamMove.objectWithPrev", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object }, prevShiftX)));
        var builtinMvInstMat = new Material(builtinMotionShader) { enableInstancing = true };
        m_Owned.Add(builtinMvInstMat);
        RecStr("builtin.mvCamMove.instObject", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshInstanced", new RenderParams(builtinMvInstMat) { motionVectorMode = MotionVectorGenerationMode.Object })));
        RecStr("builtin.mvCamMove.instForceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshInstanced", new RenderParams(builtinMvInstMat) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));
        RecStr("builtin.mvCamMove.meshPrimObject", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshPrimitives", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object })));
        RecStr("builtin.mvCamMove.meshPrimForceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshPrimitives", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));
        RecStr("builtin.mvCamMove.meshIndObject", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshIndirect", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.Object })));
        RecStr("builtin.mvCamMove.meshIndForceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderMeshIndirect", new RenderParams(builtinMvMat) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));
        RecStr("builtin.mvCamMove.procObject", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRed) { motionVectorMode = MotionVectorGenerationMode.Object })));
        RecStr("builtin.mvCamMove.procForceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRed) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));
        RecStr("builtin.mvCamMove.procDisabledMvForceNoMotion", RunBuiltinMv(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRedDisabledMv) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion })));

        // Restore camera for SRP tests.
        camGo.transform.position = Vector3.zero;
        cam.depthTextureMode = DepthTextureMode.None;
        DestroyImmediate(post);
        yield return null;

        // --- Setup minimal SRP ---
        var srp = ScriptableObject.CreateInstance<RenderParamsSrpAsset>();
        m_Owned.Add(srp);
        GraphicsSettings.defaultRenderPipeline = srp;

        Color RunSrp(Action queueDraws, string passTag, SortingCriteria sorting, uint filterRenderingLayerMask,
            bool excludeMotionVectorObjects = false, PerObjectData perObjectData = PerObjectData.None)
        {
            RenderParamsSrpAsset.OnRender = (ctx, c, cr) =>
            {
                var cmd = new CommandBuffer { name = "ProbePass" };
                cmd.SetRenderTarget(rtFloat);
                cmd.ClearRenderTarget(true, true, new Color(0f, 0f, 0f, 0f));
                cmd.SetViewProjectionMatrices(c.worldToCameraMatrix, c.projectionMatrix);
                var ds = new DrawingSettings(new ShaderTagId(passTag), new SortingSettings(c) { criteria = sorting })
                {
                    perObjectData = perObjectData,
                };
                var fs = new FilteringSettings(RenderQueueRange.all, -1, filterRenderingLayerMask)
                {
                    excludeMotionVectorObjects = excludeMotionVectorObjects,
                };
                var rlDesc = new RendererListParams(cr, ds, fs);
                var rl = ctx.CreateRendererList(ref rlDesc);
                cmd.DrawRendererList(rl);
                ctx.ExecuteCommandBuffer(cmd);
                cmd.Dispose();
            };
            queueDraws();
            cam.Render();
            RenderParamsSrpAsset.OnRender = null;
            return ReadCenter(rtFloat);
        }

        // --- 3. RenderParams.renderingLayerMask across all 8 Graphics.Render* methods ---
        foreach (var method in allMethods)
        {
            var mLayer = IsProc(method) ? procLayer : matLayer;
            // Matching filter + shader unity_RenderingLayer.x readback.
            var cMatch = RunSrp(() =>
            {
                var rp = new RenderParams(mLayer) { renderingLayerMask = MaskBit2 | MaskBit5 };
                SubmitMethodPlaced(method, rp);
            }, "SRPDefaultUnlit", SortingCriteria.None, MaskBit2);
            RecInt("rlm." + method + ".matchShader", DecodeLayerMask(cMatch));

            // Non-matching filter -> excluded (returns -1).
            var cMiss = RunSrp(() =>
            {
                var rp = new RenderParams(mLayer) { renderingLayerMask = MaskBit5 };
                SubmitMethodPlaced(method, rp);
            }, "SRPDefaultUnlit", SortingCriteria.None, MaskBit2);
            RecInt("rlm." + method + ".miss", DecodeLayerMask(cMiss));
        }

        // --- 4. RenderParams.rendererPriority across all 8 Graphics.Render* methods ---
        // Lower rendererPriority draws FIRST, higher draws LAST (overwriting with ZTest Always).
        foreach (var method in allMethods)
        {
            var mA = IsProc(method) ? procRed : matRed;
            var mB = IsProc(method) ? procGreen : matGreen;

            // Submit Red (prio +10) first, Green (prio -10) second -> Green draws first, Red draws second -> Red wins!
            var cHighFirst = RunSrp(() =>
            {
                SubmitMethodPlaced(method, new RenderParams(mA) { rendererPriority = 10 });
                SubmitMethodPlaced(method, new RenderParams(mB) { rendererPriority = -10 });
            }, "SRPDefaultUnlit", SortingCriteria.RendererPriority, uint.MaxValue);
            RecStr("prio." + method + ".highFirst", ClassifyRgb(cHighFirst));

            // Submit Red (prio -10) first, Green (prio +10) second -> Red draws first, Green draws second -> Green wins!
            var cLowFirst = RunSrp(() =>
            {
                SubmitMethodPlaced(method, new RenderParams(mA) { rendererPriority = -10 });
                SubmitMethodPlaced(method, new RenderParams(mB) { rendererPriority = 10 });
            }, "SRPDefaultUnlit", SortingCriteria.RendererPriority, uint.MaxValue);
            RecStr("prio." + method + ".lowFirst", ClassifyRgb(cLowFirst));
        }

        // Mixed scene MeshRenderer (prio 0) vs RenderMesh (prio -5 and +5).
        var sceneGo = new GameObject("SceneQuad");
        m_Owned.Add(sceneGo);
        sceneGo.transform.position = new Vector3(0f, 0f, 5f);
        sceneGo.AddComponent<MeshFilter>().sharedMesh = quad;
        var sceneMr = sceneGo.AddComponent<MeshRenderer>();
        sceneMr.sharedMaterial = matBlue;
        sceneMr.rendererPriority = 0;

        var cMixHigher = RunSrp(() =>
        {
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { rendererPriority = 5 });
        }, "SRPDefaultUnlit", SortingCriteria.RendererPriority, uint.MaxValue);
        RecStr("prio.mixed.renderMeshHigher", ClassifyRgb(cMixHigher));

        var cMixLower = RunSrp(() =>
        {
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { rendererPriority = -5 });
        }, "SRPDefaultUnlit", SortingCriteria.RendererPriority, uint.MaxValue);
        RecStr("prio.mixed.renderMeshLower", ClassifyRgb(cMixLower));

        // Scene MeshRenderer control for excludeMotionVectorObjects across Camera / Object / ForceNoMotion:
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.Camera;
        RecStr("srp.exclMv.sceneCamera", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
        RecStr("srp.exclMv.sceneObject", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion;
        RecStr("srp.exclMv.sceneForceNoMotion", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.sharedMaterial = matDisabledMv;
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
        RecStr("srp.exclMv.sceneDisabledPassObject", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion;
        RecStr("srp.exclMv.sceneDisabledPassForceNoMotion", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.sharedMaterial = matNoMv;
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
        RecStr("srp.exclMv.noMvPass.sceneObject", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion;
        RecStr("srp.exclMv.noMvPass.sceneForceNoMotion", ClassifyRgb(RunSrp(() => { }, "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        sceneMr.sharedMaterial = matBlue;

        sceneGo.SetActive(false);

        // --- 5. RenderParams.motionVectorMode & RenderMesh prevObjectToWorld in SRP ---
        string FmtMv(Color c) => c.a < 0.5f
            ? "none"
            : string.Format(CultureInfo.InvariantCulture, "prevX={0:F2}|y={1:F2}|z={2:F2}", c.r, c.g, c.b);

        var prevTranslated = Matrix4x4.Translate(new Vector3(3.25f, 0f, 5f));

        // 5a. FilteringSettings.excludeMotionVectorObjects = true across modes:
        RecStr("srp.exclMv.camera", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.Camera }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.objectWithPrev", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.Object }, prevTranslated),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.objectSamePrev", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.Object }, quadMat),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.objectNoPrev", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.Object }, null),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.forceNoMotion", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.procObject", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRed) { motionVectorMode = MotionVectorGenerationMode.Object }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.procForceNoMotion", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRed) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.instObject", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMeshInstanced", new RenderParams(matRed) { motionVectorMode = MotionVectorGenerationMode.Object }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.disabledPassWithPrev", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matDisabledMv) { motionVectorMode = MotionVectorGenerationMode.Object }, prevTranslated),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.disabledPassSamePrev", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matDisabledMv) { motionVectorMode = MotionVectorGenerationMode.Object }, quadMat),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.disabledPassForceNoMotion", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matDisabledMv) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.noMvPass.renderMeshObject", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matNoMv) { motionVectorMode = MotionVectorGenerationMode.Object }, prevTranslated),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));
        RecStr("srp.exclMv.noMvPass.renderMeshForceNoMotion", ClassifyRgb(RunSrp(() =>
            SubmitMethodPlaced("RenderMesh", new RenderParams(matNoMv) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "SRPDefaultUnlit", SortingCriteria.None, uint.MaxValue, excludeMotionVectorObjects: true)));

        // 5b. SRP MotionVectors pass (PerObjectData.MotionVectors) with enabled & disabled pass:
        RecStr("srp.mv.camera", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMv, MotionVectorGenerationMode.Camera),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mv.objectWithPrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMv, MotionVectorGenerationMode.Object, prevTranslated),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mv.objectSamePrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMv, MotionVectorGenerationMode.Object, curShift),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mv.objectNoPrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMv, MotionVectorGenerationMode.Object, null),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mv.forceNoMotion", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMv, MotionVectorGenerationMode.ForceNoMotion),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));

        // Disabled MotionVectors pass (like URP's default material): does moving / forceNoMotion still draw it?
        RecStr("srp.mvDisabled.objectWithPrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMvDisabled, MotionVectorGenerationMode.Object, prevTranslated),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.objectSamePrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMvDisabled, MotionVectorGenerationMode.Object, curShift),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.objectNoPrev", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMvDisabled, MotionVectorGenerationMode.Object, null),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.identityNoPrev", FmtMv(RunSrp(() =>
        {
            var rp = new RenderParams(matMvDisabled)
            {
                camera = cam,
                worldBounds = quadBounds,
                motionVectorMode = MotionVectorGenerationMode.Object,
            };
            Graphics.RenderMesh(rp, quadZ5, 0, Matrix4x4.identity, null);
        }, "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.forceNoMotion", FmtMv(RunSrp(() =>
            SubmitMvMesh(matMvDisabled, MotionVectorGenerationMode.ForceNoMotion),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.procObject", FmtMv(RunSrp(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRedDisabledMv) { motionVectorMode = MotionVectorGenerationMode.Object }),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.procForceNoMotion", FmtMv(RunSrp(() =>
            SubmitMethodPlaced("RenderPrimitives", new RenderParams(procRedDisabledMv) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.meshPrimObject", FmtMv(RunSrp(() =>
            SubmitMethodPlaced("RenderMeshPrimitives", new RenderParams(matMvDisabled) { motionVectorMode = MotionVectorGenerationMode.Object }),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        RecStr("srp.mvDisabled.meshPrimForceNoMotion", FmtMv(RunSrp(() =>
            SubmitMethodPlaced("RenderMeshPrimitives", new RenderParams(matMvDisabled) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
            "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));

        // Non-RenderMesh methods in SRP MotionVectors pass (all 7 remaining methods):
        foreach (var method in new[]
        {
            "RenderMeshInstanced", "RenderPrimitives", "RenderMeshPrimitives",
            "RenderPrimitivesIndirect", "RenderMeshIndirect", "RenderPrimitivesIndexed", "RenderPrimitivesIndexedIndirect",
        })
        {
            var m = IsProc(method) ? procRed : (method == "RenderMeshInstanced" ? matMvInst : matMv);
            RecStr("srp.mv." + method + ".Object", FmtMv(RunSrp(() =>
                SubmitMethodPlaced(method, new RenderParams(m) { motionVectorMode = MotionVectorGenerationMode.Object }),
                "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
            RecStr("srp.mv." + method + ".ForceNoMotion", FmtMv(RunSrp(() =>
                SubmitMethodPlaced(method, new RenderParams(m) { motionVectorMode = MotionVectorGenerationMode.ForceNoMotion }),
                "MotionVectors", SortingCriteria.None, uint.MaxValue, perObjectData: PerObjectData.MotionVectors)));
        }
    }
}
