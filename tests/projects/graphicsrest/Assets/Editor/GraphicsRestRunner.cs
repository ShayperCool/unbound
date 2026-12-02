#pragma warning disable 0618
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;

public static class GraphicsRestRunner
{
    const string OutVar = "GRAPHICS_REST_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordPassIdentifier();
            RecordShaderInfo();
            RecordShaderDataAndPassKeywords();
            RecordMixedSubShaderPasses();
            RecordLightmapEditorSettings();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    static void RecordPassIdentifier()
    {
        PassIdentifier def = default;
        Emit("passid.default", $"{def.SubshaderIndex}|{def.PassIndex}");
        var a = new PassIdentifier(2, 5);
        var b = new PassIdentifier(2, 5);
        var c = new PassIdentifier(2, 6);
        Emit("passid.ctor", $"{a.SubshaderIndex}|{a.PassIndex}");
        Emit("passid.eq", $"{a == b}|{a != c}|{a.Equals(b)}|{a.Equals((object)b)}|{a.Equals((object)"x")}|{a.GetHashCode() == b.GetHashCode()}");
    }

    static void RecordShaderInfo()
    {
        var std = Shader.Find("Standard");
        var multi = Shader.Find("Probe/GraphicsRestMulti");
        var stdInfo = ShaderUtil.GetShaderInfo(std);
        Emit("shaderinfo.std", $"{stdInfo.name}|{stdInfo.supported}|{stdInfo.hasErrors}|{stdInfo.hasWarnings}");
        var multiInfo = ShaderUtil.GetShaderInfo(multi);
        Emit("shaderinfo.multi", $"{multiInfo.name}|{multiInfo.supported}|{multiInfo.hasErrors}|{multiInfo.hasWarnings}");
        Emit("shaderinfo.null", TryEval(() => ShaderUtil.GetShaderInfo(null)));

        var all = ShaderUtil.GetAllShaderInfo();
        Emit("shaderinfo.all.nonEmpty", all != null && all.Length > 0);
        bool hasStd = false, hasMulti = false;
        ShaderInfo foundMulti = default;
        foreach (var info in all)
        {
            if (info.name == "Standard") hasStd = true;
            if (info.name == "Probe/GraphicsRestMulti") { hasMulti = true; foundMulti = info; }
        }
        Emit("shaderinfo.all.hasStd", hasStd);
        Emit("shaderinfo.all.hasMulti", hasMulti);
        Emit("shaderinfo.all.multiEntry", $"{foundMulti.name}|{foundMulti.supported}|{foundMulti.hasErrors}|{foundMulti.hasWarnings}");
    }

    static void RecordShaderDataAndPassKeywords()
    {
        var multi = Shader.Find("Probe/GraphicsRestMulti");
        var fallback = Shader.Find("Probe/GraphicsRestFallback");
        var unmatched = Shader.Find("Probe/GraphicsRestUnmatchedRP");

        // Null ShaderData check
        Emit("sdata.null", TryEval(() =>
        {
            var d = ShaderUtil.GetShaderData(null);
            return d == null ? "null" : $"obj:{d.SourceShader == null}";
        }));

        var sd = ShaderUtil.GetShaderData(multi);
        Emit("sdata.multi.sourceEq", sd.SourceShader == multi);
        Emit("sdata.multi.counts", $"sub={sd.SubshaderCount}|ser={sd.SerializedSubshaderCount}|active={sd.ActiveSubshaderIndex}");

        var s0 = sd.GetSubshader(0);
        var s1 = sd.GetSubshader(1);
        var s2 = sd.GetSubshader(2);
        Emit("sdata.multi.sub0", $"passes={s0.PassCount}|lod={s0.LevelOfDetail}|rt={s0.FindTagValue(new ShaderTagId("RenderType")).name}|custom={s0.FindTagValue(new ShaderTagId("CustomTag")).name}|miss={s0.FindTagValue(new ShaderTagId("NoSuch")).name}");
        Emit("sdata.multi.sub1", $"passes={s1.PassCount}|lod={s1.LevelOfDetail}|rt={s1.FindTagValue(new ShaderTagId("RenderType")).name}");
        Emit("sdata.multi.sub2", s2 == null ? "null" : $"passes={s2.PassCount}|lod={s2.LevelOfDetail}|fallTag={s2.FindTagValue(new ShaderTagId("FallbackTag")).name}");

        var ser0 = sd.GetSerializedSubshader(0);
        var ser1 = sd.GetSerializedSubshader(1);
        Emit("sdata.multi.ser0", $"passes={ser0.PassCount}|lod={ser0.LevelOfDetail}|rt={ser0.FindTagValue(new ShaderTagId("RenderType")).name}|custom={ser0.FindTagValue(new ShaderTagId("CustomTag")).name}");
        Emit("sdata.multi.ser1", $"passes={ser1.PassCount}|lod={ser1.LevelOfDetail}|rt={ser1.FindTagValue(new ShaderTagId("RenderType")).name}");

        // Out-of-range subshader & pass checks (suppress expected error logs? No, capture them!)
        var errLogs = new List<string>();
        Application.LogCallback cb = (msg, _, type) => { if (type == LogType.Error) errLogs.Add(msg); };
        Application.logMessageReceived += cb;
        try
        {
            var badSubNeg = sd.GetSubshader(-1);
            var badSubHi = sd.GetSubshader(99);
            var badSerHi = sd.GetSerializedSubshader(99);
            var badPassNeg = s0.GetPass(-1);
            var badPassHi = s0.GetPass(99);
            Emit("sdata.oob.nulls", $"{badSubNeg == null}|{badSubHi == null}|{badSerHi == null}|{badPassNeg == null}|{badPassHi == null}");
            Emit("sdata.oob.logCount", errLogs.Count);
        }
        finally
        {
            Application.logMessageReceived -= cb;
        }

        // Passes of subshader 0
        var p0 = s0.GetPass(0);
        var p1 = s0.GetPass(1);
        var p2 = s0.GetPass(2);
        Emit("sdata.multi.p0", $"name={p0.Name}|grab={p0.IsGrabPass}|lm={p0.FindTagValue(new ShaderTagId("LightMode")).name}|pt={p0.FindTagValue(new ShaderTagId("PassTag")).name}|miss={p0.FindTagValue(new ShaderTagId("Missing")).name}");
        Emit("sdata.multi.p0.stages", $"v={p0.HasShaderStage(ShaderType.Vertex)}|f={p0.HasShaderStage(ShaderType.Fragment)}|g={p0.HasShaderStage(ShaderType.Geometry)}|h={p0.HasShaderStage(ShaderType.Hull)}|d={p0.HasShaderStage(ShaderType.Domain)}");
        Emit("sdata.multi.p0.srcHasKw", !string.IsNullOrEmpty(p0.SourceCode) && p0.SourceCode.Contains("KW_A"));
        Emit("sdata.multi.p1", $"name={p1.Name}|grab={p1.IsGrabPass}|lm={p1.FindTagValue(new ShaderTagId("LightMode")).name}|v={p1.HasShaderStage(ShaderType.Vertex)}|f={p1.HasShaderStage(ShaderType.Fragment)}|srcEmpty={string.IsNullOrEmpty(p1.SourceCode)}");
        Emit("sdata.multi.p2", $"name={p2.Name}|grab={p2.IsGrabPass}|v={p2.HasShaderStage(ShaderType.Vertex)}|f={p2.HasShaderStage(ShaderType.Fragment)}|g={p2.HasShaderStage(ShaderType.Geometry)}|h={p2.HasShaderStage(ShaderType.Hull)}");

        // LOD switching ActiveSubshaderIndex
        int prevLod = multi.maximumLOD;
        try
        {
            multi.maximumLOD = 150;
            Emit("sdata.multi.lod150.active", $"{sd.ActiveSubshaderIndex}|{sd.ActiveSubshader?.LevelOfDetail}");
            multi.maximumLOD = 60;
            Emit("sdata.multi.lod60.active", $"{sd.ActiveSubshaderIndex}|{sd.ActiveSubshader?.LevelOfDetail}");
            multi.maximumLOD = 10;
            Emit("sdata.multi.lod10.active", $"{sd.ActiveSubshaderIndex}|{sd.ActiveSubshader == null}");
        }
        finally
        {
            multi.maximumLOD = prevLod;
        }

        // Unmatched RenderPipeline ActiveSubshaderIndex
        string prevRp = Shader.globalRenderPipeline;
        try
        {
            Shader.globalRenderPipeline = "";
            var uSd = ShaderUtil.GetShaderData(unmatched);
            Emit("sdata.rp.builtin", $"sub={uSd.SubshaderCount}|ser={uSd.SerializedSubshaderCount}|active={uSd.ActiveSubshaderIndex}|ser0Tag={uSd.GetSerializedSubshader(0).FindTagValue(new ShaderTagId("CustomRP")).name}");
            Shader.globalRenderPipeline = "NonExistentPipeline";
            Emit("sdata.rp.matched", $"active={uSd.ActiveSubshaderIndex}");
        }
        finally
        {
            Shader.globalRenderPipeline = prevRp;
        }

        // PassHasKeyword & GetPassKeywords
        var pid00 = new PassIdentifier(0, 0);
        var pid01 = new PassIdentifier(0, 1);
        var pid02 = new PassIdentifier(0, 2);
        var kwA = new LocalKeyword(multi, "KW_A");
        var kwLocal = new LocalKeyword(multi, "KW_LOCAL");
        var kwFrag = new LocalKeyword(multi, "KW_FRAG_ONLY");
        var kwFall = new LocalKeyword(multi, "KW_FALLBACK");
        var kwMissing = new LocalKeyword(multi, "KW_NONEXISTENT");

        Emit("passkw.p0.has", $"A={ShaderUtil.PassHasKeyword(multi, pid00, kwA)}|local={ShaderUtil.PassHasKeyword(multi, pid00, kwLocal)}|frag={ShaderUtil.PassHasKeyword(multi, pid00, kwFrag)}|fall={ShaderUtil.PassHasKeyword(multi, pid00, kwFall)}|miss={ShaderUtil.PassHasKeyword(multi, pid00, kwMissing)}");
        Emit("passkw.p0.stage", $"fragInV={ShaderUtil.PassHasKeyword(multi, pid00, kwFrag, ShaderType.Vertex)}|fragInF={ShaderUtil.PassHasKeyword(multi, pid00, kwFrag, ShaderType.Fragment)}|aInV={ShaderUtil.PassHasKeyword(multi, pid00, kwA, ShaderType.Vertex)}|aInF={ShaderUtil.PassHasKeyword(multi, pid00, kwA, ShaderType.Fragment)}");
        Emit("passkw.p1.grab", ShaderUtil.PassHasKeyword(multi, pid01, kwA));
        Emit("passkw.p2.geom", ShaderUtil.PassHasKeyword(multi, pid02, kwA));
        var pidFall = new PassIdentifier(2, 0);
        Emit("passkw.fallback", $"hasFall={ShaderUtil.PassHasKeyword(multi, pidFall, kwFall)}|getLen={ShaderUtil.GetPassKeywords(multi, pidFall).Length}");

        var p0Kws = ShaderUtil.GetPassKeywords(multi, pid00);
        var p0Names = new HashSet<string>(p0Kws.Select(k => k.name));
        Emit("passkw.p0.get", $"hasA={p0Names.Contains("KW_A")}|hasB={p0Names.Contains("KW_B")}|hasLocal={p0Names.Contains("KW_LOCAL")}|hasFrag={p0Names.Contains("KW_FRAG_ONLY")}|hasFall={p0Names.Contains("KW_FALLBACK")}");
        Emit("passkw.p0.exact", string.Join(",", p0Kws.Select(k => k.name).OrderBy(n => n, StringComparer.Ordinal)));

        var p0VKws = new HashSet<string>(ShaderUtil.GetPassKeywords(multi, pid00, ShaderType.Vertex).Select(k => k.name));
        var p0FKws = new HashSet<string>(ShaderUtil.GetPassKeywords(multi, pid00, ShaderType.Fragment).Select(k => k.name));
        Emit("passkw.p0.getStage", $"vHasFrag={p0VKws.Contains("KW_FRAG_ONLY")}|fHasFrag={p0FKws.Contains("KW_FRAG_ONLY")}|vHasA={p0VKws.Contains("KW_A")}");
        Emit("passkw.p0.exactStage", $"v={string.Join(",", p0VKws.OrderBy(n => n, StringComparer.Ordinal))}|f={string.Join(",", p0FKws.OrderBy(n => n, StringComparer.Ordinal))}");

        // Edge-case shader: unsupported d3d11 subshader + #if 0 geometry + absent-stage kw + skip_variants stereo
        var edge = Shader.Find("Probe/GraphicsRestEdgeCases");
        if (edge != null)
        {
            var eSd = ShaderUtil.GetShaderData(edge);
            var eSub0 = eSd.GetSubshader(0);
            var eSer0 = eSd.GetSerializedSubshader(0);
            var eSer1 = eSd.GetSerializedSubshader(1);
            Emit("edge.subshaders", $"sub={eSd.SubshaderCount}|ser={eSd.SerializedSubshaderCount}|sub0={eSub0?.FindTagValue(new ShaderTagId("Custom")).name}|ser0={eSer0?.FindTagValue(new ShaderTagId("Custom")).name}|ser1={eSer1?.FindTagValue(new ShaderTagId("Custom")).name}");
            var ep0 = eSub0?.GetPass(0);
            var epid0 = new PassIdentifier(0, 0);
            var epid1 = new PassIdentifier(1, 0);
            var kwAbsentGeom = new LocalKeyword(edge, "KW_ABSENT_GEOM");
            var kwLive = new LocalKeyword(edge, "KW_LIVE");
            var kwStereo = new LocalKeyword(edge, "STEREO_INSTANCING_ON");
            var kwStereoMultiview = new LocalKeyword(edge, "STEREO_MULTIVIEW_ON");
            Emit("edge.stagesAndKw", $"hasG={ep0?.HasShaderStage(ShaderType.Geometry)}|p0.absentGeom={ShaderUtil.PassHasKeyword(edge, epid0, kwAbsentGeom)}|p0.live={ShaderUtil.PassHasKeyword(edge, epid0, kwLive)}|p0.skipStereo={ShaderUtil.PassHasKeyword(edge, epid0, kwStereo)}|p1.absentGeom={ShaderUtil.PassHasKeyword(edge, epid1, kwAbsentGeom)}|p1.live={ShaderUtil.PassHasKeyword(edge, epid1, kwLive)}|p1.skipStereo={ShaderUtil.PassHasKeyword(edge, epid1, kwStereo)}|p1.keepStereo={ShaderUtil.PassHasKeyword(edge, epid1, kwStereoMultiview)}");
            Emit("edge.getKw0", string.Join(",", ShaderUtil.GetPassKeywords(edge, epid0).Select(k => k.name).OrderBy(n => n, StringComparer.Ordinal)));
            Emit("edge.getKw1", string.Join(",", ShaderUtil.GetPassKeywords(edge, epid1).Select(k => k.name).OrderBy(n => n, StringComparer.Ordinal)));
        }

        // Invalid inputs for PassHasKeyword / GetPassKeywords
        Emit("passkw.invalid", $"nullS={TryEval(() => ShaderUtil.PassHasKeyword(null, pid00, kwA))}|badPass={TryEval(() => ShaderUtil.PassHasKeyword(multi, new PassIdentifier(0, 99), kwA))}|badSub={TryEval(() => ShaderUtil.PassHasKeyword(multi, new PassIdentifier(99, 0), kwA))}|defKw={TryEval(() => ShaderUtil.PassHasKeyword(multi, pid00, default))}");
        Emit("passkw.getInvalid", $"nullS={TryEval(() => ShaderUtil.GetPassKeywords(null, pid00)?.Length)}|badPass={TryEval(() => ShaderUtil.GetPassKeywords(multi, new PassIdentifier(0, 99))?.Length)}");
    }

    static string SortedPassKws(Shader shader, uint subIdx, uint passIdx) =>
        string.Join(",", ShaderUtil.GetPassKeywords(shader, new PassIdentifier(subIdx, passIdx)).Select(k => k.name).OrderBy(n => n, StringComparer.Ordinal));

    static void RecordMixedSubShaderPasses()
    {
        var mixed = Shader.Find("Probe/GraphicsRestMixed");
        if (mixed != null)
        {
            var mat = new Material(mixed);
            try
            {
                Emit("mixed.runtime", $"sub={mixed.subshaderCount}|passes={mixed.passCount}|sub0Passes={mixed.GetPassCountInSubshader(0)}|q={mixed.renderQueue}|matP={mat.passCount}|matQ={mat.renderQueue}");
                Emit("mixed.findPass", $"p0={mat.FindPass("P0_D3D")}|p1={mat.FindPass("P1_GL")}|p2={mat.FindPass("P2_EXCL")}|p3={mat.FindPass("P3_GL")}|n0={mat.GetPassName(0)}|n1={mat.GetPassName(1)}");
                Emit("mixed.tags", $"lm0={mixed.FindPassTagValue(0, new ShaderTagId("LightMode")).name}|lm1={mixed.FindPassTagValue(1, new ShaderTagId("LightMode")).name}|pt0={mixed.FindPassTagValue(0, 0, new ShaderTagId("PassTag")).name}|pt1={mixed.FindPassTagValue(0, 1, new ShaderTagId("PassTag")).name}");
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(mat);
            }

            var sd = ShaderUtil.GetShaderData(mixed);
            var s0 = sd.GetSubshader(0);
            var ser0 = sd.GetSerializedSubshader(0);
            Emit("mixed.sdata", $"sub={sd.SubshaderCount}|ser={sd.SerializedSubshaderCount}|active={sd.ActiveSubshaderIndex}|s0P={s0.PassCount}|ser0P={ser0.PassCount}|ser0Custom={ser0.FindTagValue(new ShaderTagId("Custom")).name}|p0Name={s0.GetPass(0).Name}|p1Name={s0.GetPass(1).Name}|p0Tag={s0.GetPass(0).FindTagValue(new ShaderTagId("PassTag")).name}|p1Tag={s0.GetPass(1).FindTagValue(new ShaderTagId("PassTag")).name}");

            var kwD3d = new LocalKeyword(mixed, "KW_MIX_D3D");
            var kwGl1 = new LocalKeyword(mixed, "KW_MIX_GL1");
            var kwExcl = new LocalKeyword(mixed, "KW_MIX_EXCL");
            var kwGl2 = new LocalKeyword(mixed, "KW_MIX_GL2");
            Emit("mixed.passkw.has",
                $"p0D3d={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 0), kwD3d)}|p0Gl1={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 0), kwGl1)}" +
                $"|p1Gl1={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 1), kwGl1)}|p1Gl2={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 1), kwGl2)}" +
                $"|p2Excl={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 2), kwExcl)}|p3Gl2={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 3), kwGl2)}" +
                $"|p4={ShaderUtil.PassHasKeyword(mixed, new PassIdentifier(0, 4), kwGl2)}");
            Emit("mixed.passkw.get0", SortedPassKws(mixed, 0, 0));
            Emit("mixed.passkw.get1", SortedPassKws(mixed, 0, 1));
            Emit("mixed.passkw.get2", SortedPassKws(mixed, 0, 2));
            Emit("mixed.passkw.get3", SortedPassKws(mixed, 0, 3));
            Emit("mixed.passkw.get4", SortedPassKws(mixed, 0, 4));
        }

        var mixedSub = Shader.Find("Probe/GraphicsRestMixedSubOrder");
        if (mixedSub != null)
        {
            var osd = ShaderUtil.GetShaderData(mixedSub);
            var os0 = osd.GetSubshader(0);
            var oser0 = osd.GetSerializedSubshader(0);
            var oser1 = osd.GetSerializedSubshader(1);
            Emit("mixedSub.sdata", $"sub={osd.SubshaderCount}|ser={osd.SerializedSubshaderCount}|sub0Custom={os0.FindTagValue(new ShaderTagId("Custom")).name}|sub0P={os0.PassCount}|ser0Custom={oser0.FindTagValue(new ShaderTagId("Custom")).name}|ser1Custom={oser1.FindTagValue(new ShaderTagId("Custom")).name}|q={mixedSub.renderQueue}");
            Emit("mixedSub.passkw.get00", SortedPassKws(mixedSub, 0, 0));
            Emit("mixedSub.passkw.get10", SortedPassKws(mixedSub, 1, 0));
            Emit("mixedSub.passkw.get11", SortedPassKws(mixedSub, 1, 1));
            Emit("mixedSub.passkw.get12", SortedPassKws(mixedSub, 1, 2));
        }
    }

    static void RecordLightmapEditorSettings()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        // Ensure clean default state: clear scene LightingSettings so getters read defaults fallback
        Lightmapping.lightingSettings = null;
        Emit("lm.before.hasSettings", Lightmapping.TryGetLightingSettings(out _));

        // Read all active properties from defaults fallback
        Emit("lm.def.lightmapper", LightmapEditorSettings.lightmapper);
        Emit("lm.def.lightmapsMode", LightmapEditorSettings.lightmapsMode);
        Emit("lm.def.mixedBakeMode", LightmapEditorSettings.mixedBakeMode);
        Emit("lm.def.sampling", LightmapEditorSettings.sampling);
        Emit("lm.def.samples", $"{LightmapEditorSettings.directSampleCount}|{LightmapEditorSettings.indirectSampleCount}|{LightmapEditorSettings.environmentSampleCount}");
        Emit("lm.def.bounces", LightmapEditorSettings.bounces);
        Emit("lm.def.prioritizeView", LightmapEditorSettings.prioritizeView);
        Emit("lm.def.filteringMode", LightmapEditorSettings.filteringMode);
        Emit("lm.def.denoisers", $"{LightmapEditorSettings.denoiserTypeDirect}|{LightmapEditorSettings.denoiserTypeIndirect}|{LightmapEditorSettings.denoiserTypeAO}");
        Emit("lm.def.filters", $"{LightmapEditorSettings.filterTypeDirect}|{LightmapEditorSettings.filterTypeIndirect}|{LightmapEditorSettings.filterTypeAO}");
        Emit("lm.def.gauss", $"{LightmapEditorSettings.filteringGaussRadiusDirect}|{LightmapEditorSettings.filteringGaussRadiusIndirect}|{LightmapEditorSettings.filteringGaussRadiusAO}");
        Emit("lm.def.atrous", $"{LightmapEditorSettings.filteringAtrousPositionSigmaDirect}|{LightmapEditorSettings.filteringAtrousPositionSigmaIndirect}|{LightmapEditorSettings.filteringAtrousPositionSigmaAO}");
        Emit("lm.def.atlas", $"{LightmapEditorSettings.maxAtlasSize}|{LightmapEditorSettings.realtimeResolution}|{LightmapEditorSettings.bakeResolution}|{LightmapEditorSettings.textureCompression}|{LightmapEditorSettings.padding}");
        Emit("lm.def.ao", $"{LightmapEditorSettings.enableAmbientOcclusion}|{LightmapEditorSettings.aoMaxDistance}|{LightmapEditorSettings.aoExponentIndirect}|{LightmapEditorSettings.aoExponentDirect}");
        Emit("lm.def.training", $"{LightmapEditorSettings.exportTrainingData}|{LightmapEditorSettings.trainingDataDestination}");
        Emit("lm.def.reflComp", LightmapEditorSettings.reflectionCubemapCompression);

        // Internal properties via reflection
        var lmType = typeof(LightmapEditorSettings);
        var envMisProp = lmType.GetProperty("environmentMIS", BindingFlags.Static | BindingFlags.NonPublic);
        var envRefProp = lmType.GetProperty("environmentReferencePointCount", BindingFlags.Static | BindingFlags.NonPublic);
        var lpMultProp = lmType.GetProperty("lightProbeSampleCountMultiplier", BindingFlags.Static | BindingFlags.NonPublic);
        var getLmMethod = lmType.GetMethod("GetLightmapSettings", BindingFlags.Static | BindingFlags.NonPublic);
        Emit("lm.def.internal", $"{envMisProp?.GetValue(null)}|{envRefProp?.GetValue(null)}|{lpMultProp?.GetValue(null)}");
        var lmObj = getLmMethod?.Invoke(null, null) as UnityEngine.Object;
        Emit("lm.getLightmapSettings", lmObj != null ? lmObj.GetType().FullName : "null");

        // Reflection check of deprecated properties (some are marked [Obsolete(..., true)] in 6000.0)
        string ReadDepr(string propName)
        {
            var p = lmType.GetProperty(propName, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            if (p == null) return "MISSING";
            return TryEval(() => p.GetValue(null));
        }
        Emit("lm.depr.def", $"{ReadDepr("aoContrast")}|{ReadDepr("aoAmount")}|{ReadDepr("lockAtlas")}|{ReadDepr("skyLightColor")}|{ReadDepr("skyLightIntensity")}|{ReadDepr("quality")}|{ReadDepr("bounceBoost")}|{ReadDepr("finalGatherRays")}|{ReadDepr("lastUsedResolution")}|{ReadDepr("bounceIntensity")}|{ReadDepr("resolution")}|{ReadDepr("maxAtlasWidth")}|{ReadDepr("maxAtlasHeight")}");

        // Setting a property on a scene without LightingSettings auto-creates LightingSettings
        LightmapEditorSettings.bounces = 4;
        Emit("lm.afterSet.hasSettings", Lightmapping.TryGetLightingSettings(out var created));
        Emit("lm.afterSet.syncBounces", $"{LightmapEditorSettings.bounces}|{created?.maxBounces}");

        // maxAtlasHeight independent of maxAtlasSize
        var maxAtlasHeightProp = lmType.GetProperty("maxAtlasHeight", BindingFlags.Static | BindingFlags.Public);
        int origAtlasSize = LightmapEditorSettings.maxAtlasSize;
        int origAtlasHeight = (int)maxAtlasHeightProp.GetValue(null);
        try
        {
            LightmapEditorSettings.maxAtlasSize = 512;
            int afterSize512 = (int)maxAtlasHeightProp.GetValue(null);
            maxAtlasHeightProp.SetValue(null, 2048);
            int afterSet2048 = (int)maxAtlasHeightProp.GetValue(null);
            Emit("lm.mut.maxAtlasHeight", $"afterSize512={afterSize512}|afterSet2048={afterSet2048}|sizeNow={LightmapEditorSettings.maxAtlasSize}");
        }
        finally
        {
            LightmapEditorSettings.maxAtlasSize = origAtlasSize;
            maxAtlasHeightProp.SetValue(null, origAtlasHeight);
        }

        // Round-trip mutations
        LightmapEditorSettings.lightmapper = LightmapEditorSettings.Lightmapper.ProgressiveGPU;
        LightmapEditorSettings.lightmapsMode = LightmapsMode.NonDirectional;
        LightmapEditorSettings.mixedBakeMode = MixedLightingMode.Subtractive;
        LightmapEditorSettings.sampling = LightmapEditorSettings.Sampling.Auto;
        Emit("lm.mut.samplingAfterAuto", LightmapEditorSettings.sampling);
        LightmapEditorSettings.directSampleCount = 64;
        Emit("lm.mut.samplingAfterDirect", LightmapEditorSettings.sampling);
        LightmapEditorSettings.indirectSampleCount = 128;
        LightmapEditorSettings.environmentSampleCount = 512;
        LightmapEditorSettings.prioritizeView = false;
        LightmapEditorSettings.filteringMode = LightmapEditorSettings.FilterMode.Advanced;
        LightmapEditorSettings.denoiserTypeDirect = LightmapEditorSettings.DenoiserType.OpenImage;
        LightmapEditorSettings.denoiserTypeIndirect = LightmapEditorSettings.DenoiserType.None;
        LightmapEditorSettings.denoiserTypeAO = LightmapEditorSettings.DenoiserType.OpenImage;
        LightmapEditorSettings.filterTypeDirect = LightmapEditorSettings.FilterType.ATrous;
        LightmapEditorSettings.filterTypeIndirect = LightmapEditorSettings.FilterType.None;
        LightmapEditorSettings.filterTypeAO = LightmapEditorSettings.FilterType.ATrous;
        LightmapEditorSettings.filteringGaussRadiusDirect = 3;
        LightmapEditorSettings.filteringGaussRadiusIndirect = 4;
        LightmapEditorSettings.filteringGaussRadiusAO = 2;
        LightmapEditorSettings.filteringAtrousPositionSigmaDirect = 1.25f;
        LightmapEditorSettings.filteringAtrousPositionSigmaIndirect = 1.5f;
        LightmapEditorSettings.filteringAtrousPositionSigmaAO = 0.75f;
        LightmapEditorSettings.maxAtlasSize = 512;
        LightmapEditorSettings.realtimeResolution = 3.5f;
        LightmapEditorSettings.bakeResolution = 25f;
        LightmapEditorSettings.textureCompression = false;
        LightmapEditorSettings.enableAmbientOcclusion = true;
        LightmapEditorSettings.aoMaxDistance = 2.5f;
        LightmapEditorSettings.aoExponentIndirect = 1.5f;
        LightmapEditorSettings.aoExponentDirect = 0.5f;
        LightmapEditorSettings.padding = 6;
        LightmapEditorSettings.exportTrainingData = true;
        LightmapEditorSettings.trainingDataDestination = "CustomData";
        envMisProp?.SetValue(null, 0);
        envRefProp?.SetValue(null, 1024);
        lpMultProp?.SetValue(null, 2f);

        var prevRefl = LightmapEditorSettings.reflectionCubemapCompression;
        LightmapEditorSettings.reflectionCubemapCompression = ReflectionCubemapCompression.Uncompressed;
        var reflAfter = LightmapEditorSettings.reflectionCubemapCompression;

        Emit("lm.mut.vals", $"{LightmapEditorSettings.lightmapper}|{LightmapEditorSettings.lightmapsMode}|{LightmapEditorSettings.mixedBakeMode}|{LightmapEditorSettings.sampling}|{LightmapEditorSettings.directSampleCount}|{LightmapEditorSettings.indirectSampleCount}|{LightmapEditorSettings.environmentSampleCount}|{LightmapEditorSettings.prioritizeView}|{LightmapEditorSettings.filteringMode}");
        Emit("lm.mut.denoiseFilter", $"{LightmapEditorSettings.denoiserTypeDirect}|{LightmapEditorSettings.denoiserTypeIndirect}|{LightmapEditorSettings.denoiserTypeAO}|{LightmapEditorSettings.filterTypeDirect}|{LightmapEditorSettings.filterTypeIndirect}|{LightmapEditorSettings.filterTypeAO}|{LightmapEditorSettings.filteringGaussRadiusDirect}|{LightmapEditorSettings.filteringGaussRadiusIndirect}|{LightmapEditorSettings.filteringGaussRadiusAO}|{LightmapEditorSettings.filteringAtrousPositionSigmaDirect}|{LightmapEditorSettings.filteringAtrousPositionSigmaIndirect}|{LightmapEditorSettings.filteringAtrousPositionSigmaAO}");
        Emit("lm.mut.atlasAo", $"{LightmapEditorSettings.maxAtlasSize}|{LightmapEditorSettings.realtimeResolution}|{LightmapEditorSettings.bakeResolution}|{LightmapEditorSettings.textureCompression}|{LightmapEditorSettings.enableAmbientOcclusion}|{LightmapEditorSettings.aoMaxDistance}|{LightmapEditorSettings.aoExponentIndirect}|{LightmapEditorSettings.aoExponentDirect}|{LightmapEditorSettings.padding}|{LightmapEditorSettings.exportTrainingData}|{LightmapEditorSettings.trainingDataDestination}|{reflAfter}");
        Emit("lm.mut.internal", $"{envMisProp?.GetValue(null)}|{envRefProp?.GetValue(null)}|{lpMultProp?.GetValue(null)}");

        Lightmapping.lightingSettings = null;

        const string tempScenePath = "Assets/Scenes/ReflTemp.unity";
        var tempSceneDisk = Path.Combine(Application.dataPath, "Scenes", "ReflTemp.unity");
        EditorSceneManager.SaveScene(UnityEngine.SceneManagement.SceneManager.GetActiveScene(), tempScenePath, true);
        var savedText = File.Exists(tempSceneDisk) ? File.ReadAllText(tempSceneDisk) : "";
        bool hasRefl0 = savedText.Contains("m_ReflectionCompression: 0");
        EditorSceneManager.OpenScene(tempScenePath, OpenSceneMode.Single);
        var reflAfterReload = LightmapEditorSettings.reflectionCubemapCompression;
        Emit("lm.reflSaveReload", $"has0={hasRefl0}|reloaded={reflAfterReload}");
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        if (File.Exists(tempSceneDisk)) File.Delete(tempSceneDisk);
        if (File.Exists(tempSceneDisk + ".meta")) File.Delete(tempSceneDisk + ".meta");
        LightmapEditorSettings.reflectionCubemapCompression = prevRefl;
    }
}
