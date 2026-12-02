using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();

    Material m_Fill;
    Material m_Cmp;
    Material m_Raw;
    Material m_BlitRaw;
    Material m_BlitCmp;
    RenderTexture m_OutRt;
    Texture2D m_Read;
    MethodInfo m_SetShadowMode;

    void Start()
    {
        var outDir = Environment.GetEnvironmentVariable("SHADOW_SAMPLING_OUT");
        if (string.IsNullOrEmpty(outDir)) outDir = Path.Combine(Application.temporaryCachePath, "shadowsampling");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Warning || type == LogType.Exception || type == LogType.Assert)
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;
        try
        {
            m_Fill = new Material(Shader.Find("Probe/ShadowSampling/FillDepth"));
            m_Cmp = new Material(Shader.Find("Probe/ShadowSampling/SampleCmp"));
            m_Raw = new Material(Shader.Find("Probe/ShadowSampling/SampleRaw"));
            m_BlitRaw = new Material(Shader.Find("Probe/ShadowSampling/BlitRaw"));
            m_BlitCmp = new Material(Shader.Find("Probe/ShadowSampling/BlitCmp"));
            m_OutRt = new RenderTexture(1, 1, 0, RenderTextureFormat.RFloat);
            m_OutRt.Create();
            m_Read = new Texture2D(1, 1, TextureFormat.RFloat, false, true);
            m_SetShadowMode = typeof(RenderTexture).GetMethod("SetShadowSamplingMode", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);

            Record("device.reversedZ", SystemInfo.usesReversedZBuffer ? "true" : "false");

            RunStandaloneCommandBuffer();
            RunMidBufferToggleAndRawToCompare();
            RunTemporaryRt();
            RunLightAfterShadowMap();
            RunCustomSrp();
            RunDirectAndDiagnostics();
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        }
        catch (Exception e)
        {
            Record("exception", e.GetType().Name + ":" + e.Message);
        }
        finally
        {
            Application.logMessageReceived -= onLog;
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit(0);
#endif
        }
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(value)).Append("}\n");
    }

    void RecordQ(string key, float v)
    {
        // Round to twentieths (same quantization as samplerstates) so depth-buffer precision does not vary.
        int q = Mathf.RoundToInt(v * 20f);
        Record(key, q.ToString(Inv));
    }

    static string JsonStr(string s) =>
        "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    RenderTexture MakeDepthRt(ShadowSamplingMode mode, FilterMode filter = FilterMode.Bilinear)
    {
        var desc = new RenderTextureDescriptor(2, 1, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
        {
            shadowSamplingMode = mode,
        };
        var rt = new RenderTexture(desc);
        rt.filterMode = filter;
        rt.wrapMode = TextureWrapMode.Clamp;
        rt.Create();
        Graphics.Blit(null, rt, m_Fill);
        return rt;
    }

    float ReadTexel(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        m_Read.ReadPixels(new Rect(0, 0, 1, 1), 0, 0, false);
        m_Read.Apply(false, false);
        RenderTexture.active = prev;
        return m_Read.GetPixel(0, 0).r;
    }

    float SampleWith(RenderTexture shadow, Material mat)
    {
        Shader.SetGlobalTexture("_Shadow", shadow);
        Graphics.Blit(null, m_OutRt, mat);
        return ReadTexel(m_OutRt);
    }

    RenderTexture MakeOut()
    {
        var rt = new RenderTexture(1, 1, 0, RenderTextureFormat.RFloat);
        rt.Create();
        return rt;
    }

    void RunStandaloneCommandBuffer()
    {
        var rt = MakeDepthRt(ShadowSamplingMode.CompareDepths, FilterMode.Bilinear);
        Record("exec.before.mode", rt.descriptor.shadowSamplingMode.ToString());
        Record("exec.before.filter", rt.filterMode.ToString());
        RecordQ("exec.before.cmp", SampleWith(rt, m_Cmp));
        RecordQ("exec.before.raw", SampleWith(rt, m_Raw));

        // Execute a CommandBuffer that switches to RawDepth and samples both comparison & plain shaders
        var outCmp = MakeOut();
        var outRaw = MakeOut();
        var cmd = new CommandBuffer { name = "ExecRaw" };
        cmd.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
        cmd.SetGlobalTexture("_Shadow", rt);
        cmd.Blit(null, outCmp, m_Cmp);
        cmd.Blit(null, outRaw, m_Raw);
        Graphics.ExecuteCommandBuffer(cmd);
        cmd.Release();

        RecordQ("exec.inCmd.cmp", ReadTexel(outCmp));
        RecordQ("exec.inCmd.raw", ReadTexel(outRaw));
        Record("exec.after.mode", rt.descriptor.shadowSamplingMode.ToString());
        Record("exec.after.filter", rt.filterMode.ToString());
        RecordQ("exec.after.cmp", SampleWith(rt, m_Cmp));
        RecordQ("exec.after.raw", SampleWith(rt, m_Raw));

        outCmp.Release();
        outRaw.Release();
        rt.Release();
    }

    void RunMidBufferToggleAndRawToCompare()
    {
        // 1. Toggle CompareDepths -> RawDepth -> CompareDepths inside one CommandBuffer
        var rt = MakeDepthRt(ShadowSamplingMode.CompareDepths, FilterMode.Bilinear);
        var out1 = MakeOut();
        var out2 = MakeOut();
        var out3 = MakeOut();
        var cmd = new CommandBuffer { name = "MidToggle" };
        cmd.SetGlobalTexture("_Shadow", rt);
        cmd.Blit(null, out1, m_Cmp);
        cmd.SetShadowSamplingMode(rt, ShadowSamplingMode.RawDepth);
        cmd.Blit(null, out2, m_Cmp);
        cmd.SetShadowSamplingMode(rt, ShadowSamplingMode.CompareDepths);
        cmd.Blit(null, out3, m_Cmp);
        Graphics.ExecuteCommandBuffer(cmd);
        cmd.Release();

        RecordQ("toggle.step1.cmp", ReadTexel(out1));
        RecordQ("toggle.step2.raw", ReadTexel(out2));
        RecordQ("toggle.step3.cmpAgain", ReadTexel(out3));
        Record("toggle.after.mode", rt.descriptor.shadowSamplingMode.ToString());
        Record("toggle.after.filter", rt.filterMode.ToString());
        out1.Release(); out2.Release(); out3.Release(); rt.Release();

        // 2. Depth RT created with RawDepth toggled to CompareDepths via CommandBuffer
        var rawRt = MakeDepthRt(ShadowSamplingMode.RawDepth, FilterMode.Bilinear);
        Record("rawToCmp.before.mode", rawRt.descriptor.shadowSamplingMode.ToString());
        RecordQ("rawToCmp.before.cmp", SampleWith(rawRt, m_Cmp));
        var outA = MakeOut();
        var cmd2 = new CommandBuffer { name = "RawToCmp" };
        cmd2.SetShadowSamplingMode(rawRt, ShadowSamplingMode.CompareDepths);
        cmd2.SetGlobalTexture("_Shadow", rawRt);
        cmd2.Blit(null, outA, m_Cmp);
        Graphics.ExecuteCommandBuffer(cmd2);
        cmd2.Release();
        RecordQ("rawToCmp.inCmd.cmp", ReadTexel(outA));
        Record("rawToCmp.after.mode", rawRt.descriptor.shadowSamplingMode.ToString());
        Record("rawToCmp.after.filter", rawRt.filterMode.ToString());
        outA.Release(); rawRt.Release();
    }

    void RunTemporaryRt()
    {
        int id = Shader.PropertyToID("_TempShadowMap");
        var outBefore = MakeOut();
        var outRawCmp = MakeOut();
        var outRawPlain = MakeOut();
        var desc = new RenderTextureDescriptor(2, 1, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
        {
            shadowSamplingMode = ShadowSamplingMode.CompareDepths,
        };
        var cmd = new CommandBuffer { name = "TempShadow" };
        cmd.GetTemporaryRT(id, desc, FilterMode.Bilinear);
        cmd.Blit(null, id, m_Fill);
        cmd.SetGlobalTexture("_Shadow", id);
        cmd.Blit(null, outBefore, m_Cmp);
        cmd.SetShadowSamplingMode(id, ShadowSamplingMode.RawDepth);
        cmd.Blit(null, outRawCmp, m_Cmp);
        cmd.Blit(null, outRawPlain, m_Raw);
        cmd.ReleaseTemporaryRT(id);
        Graphics.ExecuteCommandBuffer(cmd);
        cmd.Release();

        RecordQ("temp.before.cmp", ReadTexel(outBefore));
        RecordQ("temp.afterRaw.cmp", ReadTexel(outRawCmp));
        RecordQ("temp.afterRaw.raw", ReadTexel(outRawPlain));
        outBefore.Release(); outRawCmp.Release(); outRawPlain.Release();
    }

    void RunLightAfterShadowMap()
    {
        var camGo = new GameObject("ShadowCam");
        var cam = camGo.AddComponent<Camera>();
        cam.transform.position = new Vector3(0f, 3f, -5f);
        cam.transform.LookAt(Vector3.zero);
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        var camRt = new RenderTexture(32, 32, 16, RenderTextureFormat.ARGB32);
        camRt.Create();
        cam.targetTexture = camRt;

        var lightGo = new GameObject("Sun");
        var light = lightGo.AddComponent<Light>();
        light.type = LightType.Directional;
        light.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
        light.shadows = LightShadows.Hard;
        light.intensity = 1f;
        light.color = Color.white;

        var floor = GameObject.CreatePrimitive(PrimitiveType.Cube);
        floor.transform.position = new Vector3(0f, -0.5f, 0f);
        floor.transform.localScale = new Vector3(10f, 1f, 10f);

        var caster = GameObject.CreatePrimitive(PrimitiveType.Cube);
        caster.transform.position = new Vector3(-0.8f, 1.5f, 0f);
        caster.transform.localScale = new Vector3(1.2f, 1.2f, 1.2f);

        var copyRt = new RenderTexture(16, 16, 0, RenderTextureFormat.RFloat);
        copyRt.Create();
        var cmpBeforeRt = new RenderTexture(16, 16, 0, RenderTextureFormat.RFloat);
        cmpBeforeRt.Create();
        var cmpAfterRt = new RenderTexture(16, 16, 0, RenderTextureFormat.RFloat);
        cmpAfterRt.Create();

        // Pass A: Blit(CurrentActive, cmpBeforeRt, BlitCmp) WITHOUT SetShadowSamplingMode ->
        // CurrentActive is still in CompareDepths mode, so extreme refZ returns uniform 1.0 (no contrast).
        var cmdBefore = new CommandBuffer { name = "AfterShadowBefore" };
        cmdBefore.Blit(BuiltinRenderTextureType.CurrentActive, cmpBeforeRt, m_BlitCmp);
        light.AddCommandBuffer(LightEvent.AfterShadowMap, cmdBefore);
        cam.Render();
        light.RemoveCommandBuffer(LightEvent.AfterShadowMap, cmdBefore);
        cmdBefore.Release();

        // Pass B: SetShadowSamplingMode(CurrentActive, RawDepth) BEFORE Blit changes CurrentActive ->
        // the exact same BlitCmp shader now reads raw stored depth (caster vs background contrast),
        // and end-of-buffer restoration keeps CompareDepths working for the camera's shadow pass.
        var cmdAfter = new CommandBuffer { name = "AfterShadowAfter" };
        cmdAfter.SetShadowSamplingMode(BuiltinRenderTextureType.CurrentActive, ShadowSamplingMode.RawDepth);
        cmdAfter.Blit(BuiltinRenderTextureType.CurrentActive, cmpAfterRt, m_BlitCmp);
        light.AddCommandBuffer(LightEvent.AfterShadowMap, cmdAfter);
        cam.Render();
        light.RemoveCommandBuffer(LightEvent.AfterShadowMap, cmdAfter);
        cmdAfter.Release();

        // Pass C: BlitRaw copy of CurrentActive in RawDepth mode
        var cmdCopy = new CommandBuffer { name = "AfterShadowCopy" };
        cmdCopy.SetShadowSamplingMode(BuiltinRenderTextureType.CurrentActive, ShadowSamplingMode.RawDepth);
        cmdCopy.Blit(BuiltinRenderTextureType.CurrentActive, copyRt, m_BlitRaw);
        light.AddCommandBuffer(LightEvent.AfterShadowMap, cmdCopy);
        cam.Render();
        light.RemoveCommandBuffer(LightEvent.AfterShadowMap, cmdCopy);
        cmdCopy.Release();

        bool HasContrast(RenderTexture rt)
        {
            var tex = new Texture2D(16, 16, TextureFormat.RFloat, false, true);
            var saved = RenderTexture.active;
            RenderTexture.active = rt;
            tex.ReadPixels(new Rect(0, 0, 16, 16), 0, 0, false);
            tex.Apply(false, false);
            RenderTexture.active = saved;
            float minD = float.MaxValue, maxD = float.MinValue;
            var px = tex.GetPixels();
            for (int i = 0; i < px.Length; i++)
            {
                if (px[i].r < minD) minD = px[i].r;
                if (px[i].r > maxD) maxD = px[i].r;
            }
            DestroyImmediate(tex);
            return (maxD - minD) > 0.01f;
        }

        Record("afterShadowMap.beforeRaw.cmpHasContrast", HasContrast(cmpBeforeRt) ? "true" : "false");
        Record("afterShadowMap.afterRaw.cmpHasContrast", HasContrast(cmpAfterRt) ? "true" : "false");
        Record("afterShadowMap.copy.hasDepthContrast", HasContrast(copyRt) ? "true" : "false");

        // Verify camera output still has lit vs shadowed pixels (shadow collector ran with CompareDepths restored)
        var prev = RenderTexture.active;
        var camTex = new Texture2D(32, 32, TextureFormat.RGBA32, false);
        RenderTexture.active = camRt;
        camTex.ReadPixels(new Rect(0, 0, 32, 32), 0, 0, false);
        camTex.Apply(false, false);
        RenderTexture.active = prev;
        float minL = 1f, maxL = 0f;
        var cpx = camTex.GetPixels();
        for (int i = 0; i < cpx.Length; i++)
        {
            float lum = cpx[i].r;
            if (lum > 0.05f)
            {
                if (lum < minL) minL = lum;
                if (lum > maxL) maxL = lum;
            }
        }
        Record("afterShadowMap.cam.hasShadowContrast", (maxL - minL) > 0.15f ? "true" : "false");

        cmpBeforeRt.Release();
        cmpAfterRt.Release();
        copyRt.Release();
        camRt.Release();
        DestroyImmediate(camTex);
        DestroyImmediate(caster);
        DestroyImmediate(floor);
        DestroyImmediate(lightGo);
        DestroyImmediate(camGo);
    }

    sealed class TestPipelineAsset : RenderPipelineAsset<TestPipeline>
    {
        public RenderTexture Shadow;
        public RenderTexture OutCmp;
        public RenderTexture OutRaw;
        public Material MatCmp;
        public Material MatRaw;
        protected override RenderPipeline CreatePipeline() => new TestPipeline(this);
    }

    sealed class TestPipeline : RenderPipeline
    {
        readonly TestPipelineAsset m_Asset;
        public TestPipeline(TestPipelineAsset asset) => m_Asset = asset;
        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            var cmd = new CommandBuffer { name = "SrpShadowMode" };
            cmd.SetShadowSamplingMode(m_Asset.Shadow, ShadowSamplingMode.RawDepth);
            cmd.SetGlobalTexture("_Shadow", m_Asset.Shadow);
            cmd.Blit(null, m_Asset.OutCmp, m_Asset.MatCmp);
            cmd.Blit(null, m_Asset.OutRaw, m_Asset.MatRaw);
            context.ExecuteCommandBuffer(cmd);
            context.Submit();
            cmd.Release();
        }
    }

    void RunCustomSrp()
    {
        var rt = MakeDepthRt(ShadowSamplingMode.CompareDepths, FilterMode.Bilinear);
        var outCmp = MakeOut();
        var outRaw = MakeOut();
        var prevRp = GraphicsSettings.defaultRenderPipeline;
        var asset = ScriptableObject.CreateInstance<TestPipelineAsset>();
        asset.Shadow = rt;
        asset.OutCmp = outCmp;
        asset.OutRaw = outRaw;
        asset.MatCmp = m_Cmp;
        asset.MatRaw = m_Raw;

        var camGo = new GameObject("SrpCam");
        var cam = camGo.AddComponent<Camera>();
        try
        {
            GraphicsSettings.defaultRenderPipeline = asset;
            cam.Render();
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = prevRp;
        }

        RecordQ("srp.inCmd.cmp", ReadTexel(outCmp));
        RecordQ("srp.inCmd.raw", ReadTexel(outRaw));
        Record("srp.after.mode", rt.descriptor.shadowSamplingMode.ToString());
        Record("srp.after.filter", rt.filterMode.ToString());

        DestroyImmediate(camGo);
        DestroyImmediate(asset);
        outCmp.Release(); outRaw.Release(); rt.Release();
    }

    void RunDirectAndDiagnostics()
    {
        // 1. Direct internal RenderTexture.SetShadowSamplingMode before Create() on None -> RawDepth
        var uncreated = new RenderTexture(new RenderTextureDescriptor(2, 1, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt)
        {
            shadowSamplingMode = ShadowSamplingMode.None,
        });
        m_Logs.Clear();
        m_SetShadowMode.Invoke(uncreated, new object[] { ShadowSamplingMode.RawDepth });
        Record("direct.uncreated.mode", uncreated.descriptor.shadowSamplingMode.ToString());
        Record("direct.uncreated.logs", m_Logs.Count.ToString(Inv));
        uncreated.Create();
        Graphics.Blit(null, uncreated, m_Fill);
        m_SetShadowMode.Invoke(uncreated, new object[] { ShadowSamplingMode.CompareDepths });
        Record("direct.createdRawToCmp.mode", uncreated.descriptor.shadowSamplingMode.ToString());
        RecordQ("direct.createdRawToCmp.cmp", SampleWith(uncreated, m_Cmp));
        uncreated.Release();

        // 2. Created Depth RT with ShadowSamplingMode.None -> SetShadowSamplingMode(RawDepth) must error & keep None
        var depthNone = MakeDepthRt(ShadowSamplingMode.None, FilterMode.Bilinear);
        m_Logs.Clear();
        var cmdNone = new CommandBuffer { name = "ErrNone" };
        cmdNone.SetShadowSamplingMode(depthNone, ShadowSamplingMode.RawDepth);
        Graphics.ExecuteCommandBuffer(cmdNone);
        cmdNone.Release();
        Record("diag.createdNone.mode", depthNone.descriptor.shadowSamplingMode.ToString());
        Record("diag.createdNone.logCount", m_Logs.Count.ToString(Inv));
        Record("diag.createdNone.log0", m_Logs.Count > 0 ? m_Logs[0] : "");
        depthNone.Release();

        // 3. Color+Depth RT -> CommandBuffer.SetShadowSamplingMode must error "depth-only"
        var colorRt = new RenderTexture(2, 1, 24, RenderTextureFormat.ARGB32);
        colorRt.Create();
        m_Logs.Clear();
        var cmdColor = new CommandBuffer { name = "ErrColor" };
        cmdColor.SetShadowSamplingMode(colorRt, ShadowSamplingMode.RawDepth);
        Graphics.ExecuteCommandBuffer(cmdColor);
        cmdColor.Release();
        Record("diag.colorRt.logCount", m_Logs.Count.ToString(Inv));
        Record("diag.colorRt.log0", m_Logs.Count > 0 ? m_Logs[0] : "");
        colorRt.Release();

        // 4. Created Shadowmap RT passed ShadowSamplingMode.None
        var shadowToNone = MakeDepthRt(ShadowSamplingMode.CompareDepths, FilterMode.Bilinear);
        var outNone = MakeOut();
        m_Logs.Clear();
        var cmdToNone = new CommandBuffer { name = "ShadowToNone" };
        cmdToNone.SetShadowSamplingMode(shadowToNone, ShadowSamplingMode.None);
        cmdToNone.SetGlobalTexture("_Shadow", shadowToNone);
        cmdToNone.Blit(null, outNone, m_Cmp);
        Graphics.ExecuteCommandBuffer(cmdToNone);
        cmdToNone.Release();
        Record("diag.shadowToNone.logCount", m_Logs.Count.ToString(Inv));
        Record("diag.shadowToNone.log0", m_Logs.Count > 0 ? m_Logs[0] : "");
        Record("diag.shadowToNone.afterMode", shadowToNone.descriptor.shadowSamplingMode.ToString());
        Record("diag.shadowToNone.afterFilter", shadowToNone.filterMode.ToString());
        RecordQ("diag.shadowToNone.inCmd.cmp", ReadTexel(outNone));
        outNone.Release();
        shadowToNone.Release();

        // 5. Texture2D (non-RT) target
        var tex2d = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        m_Logs.Clear();
        var cmdTex = new CommandBuffer { name = "ErrTex2D" };
        cmdTex.SetShadowSamplingMode(tex2d, ShadowSamplingMode.RawDepth);
        Graphics.ExecuteCommandBuffer(cmdTex);
        cmdTex.Release();
        Record("diag.tex2d.logCount", m_Logs.Count.ToString(Inv));
        Record("diag.tex2d.log0", m_Logs.Count > 0 ? m_Logs[0] : "");
        DestroyImmediate(tex2d);
    }
}
