using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

/// <summary>
/// Parity probe for Unity 6000.0.71f1 Shader SubShader selection, Material.GetTag (missing first
/// tag before a later tagged SubShader, searchFallbacks, case-insensitive tag names, overrides),
/// Shader.globalRenderPipeline SRP selection, negative maximumLOD/globalMaximumLOD selection,
/// backend/device-excluded SubShaders and mixed-pass rejection, and Material.FindPass /
/// Material.GetPassName / Shader.passCount / FindSubshaderTagValue / FindPassTagValue.
/// </summary>
public class ShaderSubSelectionProbe : MonoBehaviour
{
    static string s_Directory;
    static StreamWriter s_Output;
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static RenderTexture s_Target;
    static Mesh s_Quad;

    static string Escape(string s)
    {
        var b = new StringBuilder();
        foreach (var c in s)
        {
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c == '\n') b.Append("\\n");
            else if (c == '\r') b.Append("\\r");
            else if (c == '\t') b.Append("\\t");
            else if (c < ' ') b.Append("\\u").Append(((int)c).ToString("x4"));
            else b.Append(c);
        }
        return b.ToString();
    }

    static void Row(string key, object value)
    {
        if (!s_Keys.Add(key)) key += ".again" + s_Keys.Count;
        s_Output.Write("{\"k\":\"" + Escape(key) + "\",\"v\":\"" + Escape(Text(value)) + "\"}\n");
    }

    static string Text(object value)
    {
        switch (value)
        {
            case null: return "null";
            case bool b: return b ? "true" : "false";
            case ShaderTagId tid: return tid == ShaderTagId.none ? "<none>" : tid.name;
            case Object o: return o != null ? o.name : "null";
            default: return Convert.ToString(value, CultureInfo.InvariantCulture);
        }
    }

    static void Read(string key, Func<object> read)
    {
        try { Row(key, read()); }
        catch (Exception e) { Row(key + ".exception", e.GetType().Name + ": " + e.Message); }
    }

    static void Section(string name, Action body)
    {
        try { body(); }
        catch (Exception e) { Row(name + ".exception", e.GetType().Name + ": " + e.Message); }
    }

    /// <summary>Draws pass 0 of material into a 4x4 RGBA32 target and returns "r,g,b" or "none".</summary>
    static string Drawn(Material material, int pass = 0)
    {
        if (s_Target == null)
        {
            s_Target = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm) { name = "subsel" };
            s_Quad = new Mesh();
            s_Quad.vertices = new[] { new Vector3(-1, -1, 0), new Vector3(-1, 1, 0), new Vector3(1, 1, 0), new Vector3(1, -1, 0) };
            s_Quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        }
        var buffer = new CommandBuffer();
        buffer.SetRenderTarget(s_Target);
        buffer.ClearRenderTarget(true, true, new Color(0, 0, 0, 0));
        buffer.SetViewProjectionMatrices(Matrix4x4.identity, Matrix4x4.identity);
        buffer.DrawMesh(s_Quad, Matrix4x4.identity, material, 0, pass);
        Graphics.ExecuteCommandBuffer(buffer);
        buffer.Release();
        var previous = RenderTexture.active;
        RenderTexture.active = s_Target;
        var read = new Texture2D(4, 4, TextureFormat.RGBA32, false);
        read.ReadPixels(new Rect(0, 0, 4, 4), 0, 0);
        RenderTexture.active = previous;
        Color32 c = read.GetPixel(2, 2);
        Object.DestroyImmediate(read);
        return c.a == 0 ? "none" : c.r + "," + c.g + "," + c.b;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        s_Directory = Environment.GetEnvironmentVariable("SHADER_SUBSEL_OUT");
        if (string.IsNullOrEmpty(s_Directory)) return;
        var go = new GameObject("probe camera");
        go.AddComponent<Camera>();
        go.AddComponent<ShaderSubSelectionProbe>();
    }

    void Update()
    {
        if (Time.frameCount < 3) return;
        enabled = false;
        try
        {
            Directory.CreateDirectory(s_Directory);
            using (s_Output = new StreamWriter(Path.Combine(s_Directory, "values.jsonl")))
            {
                Section("context", RecordContext);
                Section("tagOrder", RecordTagOrder);
                Section("pipeline", RecordPipeline);
                Section("negLod", RecordNegativeLod);
                Section("excluded", RecordExcluded);
                s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
            }
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    static void RecordContext()
    {
        Row("context.globalRenderPipeline", Shader.globalRenderPipeline);
        Row("context.globalMaximumLOD", Shader.globalMaximumLOD);
    }

    // 1. First SubShader missing a tag followed by a later tagged SubShader (+ overrides, case).
    static void RecordTagOrder()
    {
        var shader = Shader.Find("Probe/SubSel/TagOrder");
        Row("tagOrder.found", shader != null);
        if (shader == null) return;
        Row("tagOrder.isSupported", shader.isSupported);
        Row("tagOrder.subshaderCount", shader.subshaderCount);
        Row("tagOrder.passCounts", string.Join(",", Enumerable.Range(0, shader.subshaderCount).Select(i => shader.GetPassCountInSubshader(i))));
        for (int s = 0; s < shader.subshaderCount; s++)
        {
            Row("tagOrder.sub" + s + ".OnlyFirst", shader.FindSubshaderTagValue(s, new ShaderTagId("OnlyFirst")));
            Row("tagOrder.sub" + s + ".LaterTag", shader.FindSubshaderTagValue(s, new ShaderTagId("LaterTag")));
            Row("tagOrder.sub" + s + ".Sub2Only", shader.FindSubshaderTagValue(s, new ShaderTagId("Sub2Only")));
            Row("tagOrder.sub" + s + ".FallOnly", shader.FindSubshaderTagValue(s, new ShaderTagId("FallOnly")));
            Row("tagOrder.sub" + s + ".Shared", shader.FindSubshaderTagValue(s, new ShaderTagId("Shared")));
        }

        var mat = new Material(shader);
        void ProbeState(string label)
        {
            Row(label + ".queue", shader.renderQueue);
            Row(label + ".passCount", shader.passCount);
            Row(label + ".mat.passCount", mat.passCount);
            Row(label + ".drawn", Drawn(mat));
            foreach (var tag in new[] { "OnlyFirst", "onlyfirst", "LaterTag", "latertag", "Sub2Only", "FallOnly", "Shared", "Missing" })
            {
                Row(label + ".tag." + tag + ".noFb", mat.GetTag(tag, false, "def"));
                Row(label + ".tag." + tag + ".fb", mat.GetTag(tag, true, "def"));
            }
            foreach (var pass in new[] { "FirstPass", "firstpass", "AlphaPass", "LowPass", "FbPass0", "FbPass1" })
                Row(label + ".findPass." + pass, mat.FindPass(pass));
            Row(label + ".passName0", mat.GetPassName(0));
            Row(label + ".passTag0.LightMode", shader.FindPassTagValue(0, new ShaderTagId("LightMode")));
            Row(label + ".passTag0.PassRole", shader.FindPassTagValue(0, new ShaderTagId("PassRole")));
        }

        ProbeState("tagOrder.default");

        shader.maximumLOD = 150; // selects SubShader 2 (LOD 100)
        ProbeState("tagOrder.lod150");

        shader.maximumLOD = 75; // selects Fallback (LOD 50)
        ProbeState("tagOrder.lod75");

        shader.maximumLOD = -1;
        var prevRp = Shader.globalRenderPipeline;
        try
        {
            Shader.globalRenderPipeline = "AlphaRP";
            shader.maximumLOD = 250; // selects SubShader 1 (AlphaRP, LOD 200)
            ProbeState("tagOrder.alphaLod250");
        }
        finally
        {
            shader.maximumLOD = -1;
            Shader.globalRenderPipeline = prevRp;
        }

        // Override tag precedence, case-insensitivity, and clearing.
        mat.SetOverrideTag("LaterTag", "overridden");
        Row("tagOrder.override.exact.noFb", mat.GetTag("LaterTag", false, "def"));
        Row("tagOrder.override.exact.fb", mat.GetTag("LaterTag", true, "def"));
        Row("tagOrder.override.lower.noFb", mat.GetTag("latertag", false, "def"));
        Row("tagOrder.override.lower.fb", mat.GetTag("latertag", true, "def"));
        mat.SetOverrideTag("LaterTag", "");
        Row("tagOrder.override.cleared.noFb", mat.GetTag("LaterTag", false, "def"));
        Row("tagOrder.override.cleared.fb", mat.GetTag("LaterTag", true, "def"));

        Object.DestroyImmediate(mat);
    }

    // 2. Shader.globalRenderPipeline / SRP selection & FindPass/tag queries.
    static void RecordPipeline()
    {
        var pipe = Shader.Find("Probe/SubSel/Pipeline");
        var noFb = Shader.Find("Probe/SubSel/PipelineNoFallback");
        Row("pipeline.found", (pipe != null) + "," + (noFb != null));
        if (pipe == null || noFb == null) return;

        var matPipe = new Material(pipe);
        var matNoFb = new Material(noFb);
        var prevRp = Shader.globalRenderPipeline;
        var prevGlobalLod = Shader.globalMaximumLOD;
        try
        {
            var cases = new (string Label, string Rp)[]
            {
                ("builtin", ""),
                ("alpha", "AlphaRP"),
                ("beta", "BetaRP"),
                ("gamma", "GammaRP"),
                ("alphaBeta", "AlphaRP,BetaRP"),
                ("betaGamma", "BetaRP,GammaRP"),
                ("emptyElem", "AlphaRP,,BetaRP"),
                ("spaced", "Foo, AlphaRP"),
                ("unmatched", "UnmatchedRP"),
                ("lower", "alpharp"),
            };

            foreach (var (label, rp) in cases)
            {
                Shader.globalRenderPipeline = rp;
                var p = "pipeline." + label + ".pipe";
                Row(p + ".queue", pipe.renderQueue);
                Row(p + ".passCount", pipe.passCount);
                Row(p + ".mat.passCount", matPipe.passCount);
                Row(p + ".subId.noFb", matPipe.GetTag("SubId", false, "def"));
                Row(p + ".subId.fb", matPipe.GetTag("SubId", true, "def"));
                Row(p + ".drawn", Drawn(matPipe));
                foreach (var pass in new[] { "AB_First", "ab_second", "", "GammaOnly", "EmptyTagPass", "FbPass0" })
                    Row(p + ".findPass." + (pass.Length == 0 ? "<empty>" : pass), matPipe.FindPass(pass));
                Row(p + ".passName0", matPipe.GetPassName(0));
                Row(p + ".passTag0.LightMode", pipe.FindPassTagValue(0, new ShaderTagId("LightMode")));
                Row(p + ".passTag0.PassRole", pipe.FindPassTagValue(0, new ShaderTagId("PassRole")));

                var n = "pipeline." + label + ".noFb";
                Row(n + ".isSupported", noFb.isSupported);
                Row(n + ".queue", noFb.renderQueue);
                Row(n + ".passCount", noFb.passCount);
                Row(n + ".mat.passCount", matNoFb.passCount);
                Row(n + ".subId.noFb", matNoFb.GetTag("SubId", false, "def"));
                Row(n + ".subId.fb", matNoFb.GetTag("SubId", true, "def"));
                Row(n + ".drawn", Drawn(matNoFb));
                foreach (var pass in new[] { "NfAlpha0", "nfalpha1", "NfBeta0", "" })
                    Row(n + ".findPass." + (pass.Length == 0 ? "<empty>" : pass), matNoFb.FindPass(pass));
                Row(n + ".passName0", matNoFb.GetPassName(0));
                Row(n + ".passTag0.LightMode", noFb.FindPassTagValue(0, new ShaderTagId("LightMode")));
                Row(n + ".passTag0.PassRole", noFb.FindPassTagValue(0, new ShaderTagId("PassRole")));
            }

            // SRP + LOD out of reach on Pipeline (falls through to SubShader 0 for queries, draws nothing).
            Shader.globalRenderPipeline = "AlphaRP";
            pipe.maximumLOD = 25;
            Row("pipeline.alphaLod25.queue", pipe.renderQueue);
            Row("pipeline.alphaLod25.passCount", pipe.passCount);
            Row("pipeline.alphaLod25.subId.noFb", matPipe.GetTag("SubId", false, "def"));
            Row("pipeline.alphaLod25.findPass.AB_First", matPipe.FindPass("AB_First"));
            Row("pipeline.alphaLod25.findPass.AB_Second", matPipe.FindPass("AB_Second"));
            Row("pipeline.alphaLod25.passName0", matPipe.GetPassName(0));
            Row("pipeline.alphaLod25.passTag0.LightMode", pipe.FindPassTagValue(0, new ShaderTagId("LightMode")));
            Row("pipeline.alphaLod25.drawn", Drawn(matPipe));

            // SRP + LOD selecting Fallback on Pipeline.
            pipe.maximumLOD = 75;
            Row("pipeline.alphaLod75.queue", pipe.renderQueue);
            Row("pipeline.alphaLod75.passCount", pipe.passCount);
            Row("pipeline.alphaLod75.subId.noFb", matPipe.GetTag("SubId", false, "def"));
            Row("pipeline.alphaLod75.findPass.FbPass0", matPipe.FindPass("FbPass0"));
            Row("pipeline.alphaLod75.findPass.FbPass1", matPipe.FindPass("FbPass1"));
            Row("pipeline.alphaLod75.passName0", matPipe.GetPassName(0));
            Row("pipeline.alphaLod75.passTag0.LightMode", pipe.FindPassTagValue(0, new ShaderTagId("LightMode")));
            Row("pipeline.alphaLod75.drawn", Drawn(matPipe));
        }
        finally
        {
            pipe.maximumLOD = -1;
            noFb.maximumLOD = -1;
            Shader.globalRenderPipeline = prevRp;
            Shader.globalMaximumLOD = prevGlobalLod;
            Object.DestroyImmediate(matPipe);
            Object.DestroyImmediate(matNoFb);
        }
    }

    // 3. Negative maximumLOD and negative globalMaximumLOD selection.
    static void RecordNegativeLod()
    {
        var shader = Shader.Find("Probe/SubSel/NegLod");
        Row("negLod.found", shader != null);
        if (shader == null) return;
        var mat = new Material(shader);
        var prevGlobal = Shader.globalMaximumLOD;
        try
        {
            var cases = new (string Label, int ShaderLod, int GlobalLod)[]
            {
                ("default", -1, int.MaxValue),
                ("shader100", 100, int.MaxValue),
                ("shader0", 0, int.MaxValue),
                ("shaderNeg2", -2, int.MaxValue),
                ("shaderNeg100", -100, int.MaxValue),
                ("globalNeg5", -1, -5),
                ("globalNeg1", -1, -1),
                ("globalNeg5Shader0", 0, -5),
                ("globalNeg5Shader250", 250, -5),
                ("global0", -1, 0),
            };
            foreach (var (label, sLod, gLod) in cases)
            {
                Shader.globalMaximumLOD = gLod;
                shader.maximumLOD = sLod;
                var p = "negLod." + label;
                Row(p + ".maximumLOD", shader.maximumLOD);
                Row(p + ".globalMaximumLOD", Shader.globalMaximumLOD);
                Row(p + ".queue", shader.renderQueue);
                Row(p + ".passCount", shader.passCount);
                Row(p + ".mat.passCount", mat.passCount);
                Row(p + ".subId.noFb", mat.GetTag("SubId", false, "def"));
                Row(p + ".subId.fb", mat.GetTag("SubId", true, "def"));
                Row(p + ".findPass.Lod200_A", mat.FindPass("Lod200_A"));
                Row(p + ".findPass.Lod200_B", mat.FindPass("Lod200_B"));
                Row(p + ".findPass.Lod0_A", mat.FindPass("Lod0_A"));
                Row(p + ".passName0", mat.GetPassName(0));
                Row(p + ".passTag0.LightMode", shader.FindPassTagValue(0, new ShaderTagId("LightMode")));
                Row(p + ".passTag0.PassRole", shader.FindPassTagValue(0, new ShaderTagId("PassRole")));
                Row(p + ".drawn", Drawn(mat));
            }
        }
        finally
        {
            shader.maximumLOD = -1;
            Shader.globalMaximumLOD = prevGlobal;
            Object.DestroyImmediate(mat);
        }
    }

    // 4. Backend/device-excluded SubShaders, mixed-pass rejection, Fallbacks, isSupported.
    static void RecordExcluded()
    {
        var specs = new (string Name, string[] PassNames, string[] ExtraTags)[]
        {
            ("Probe/SubSel/ExclNoFall", new[] { "D3DOnly", "" }, new[] { "SubId" }),
            ("Probe/SubSel/ExclWithFall", new[] { "OwnExcl", "FbPass0", "FbPass1" }, new[] { "SubId", "ExclOnlyTag", "FallOnly" }),
            ("Probe/SubSel/ExclDeadFall", new[] { "OwnDead", "D3DOnly" }, new[] { "SubId" }),
            ("Probe/SubSel/ExclFirstTagged", new[] { "ExclP0", "KeptP0", "KeptP1" }, new[] { "SubId", "ExclOnlyTag", "KeptTag" }),
            ("Probe/SubSel/MixedUntagged", new[] { "DropUntagged", "SurviveUntagged", "Sub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedForward", new[] { "FwdBaseKeep", "FwdAddDrop", "FwdSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedShadow", new[] { "ShFwdKeep", "ShCasterDrop", "ShSub1" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedShadowSibling", new[] { "ShSibDrop", "ShSibSecond", "ShSibFwdKeep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedVertex", new[] { "VtxDrop", "VtxCustomSurvive", "VtxSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedVertexLM", new[] { "VlmDrop", "VlmCustomSurvive", "VlmSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedVertexLMRGBM", new[] { "VlmrDrop", "VlmrCustomSurvive", "VlmrSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedAlways", new[] { "AlwDrop", "AlwSib", "AlwCustomKeep", "AlwSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedPrepass", new[] { "PreBaseDrop", "PreBaseSame", "PreFinalSib", "PreCustomKeep", "PreSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedPrepassUsePass", new[] { "PreUpDrop", "DonorPreBase", "PreUpFinalKeep", "PreUpCustomKeep", "PreUpSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedPrepassUsePassInherit", new[] { "PreInhDrop", "InhPreBase", "PreInhFinalKeep", "PreInhSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/UsePassDupUser", new[] { "DupTarget" }, new[] { "SubId" }),
            ("Probe/SubSel/UsePassChainUser", new[] { "ChainTarget" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedPrepassFinal", new[] { "PreFinalDrop", "PreFinalSame", "PreBaseSib", "PreFCustomKeep", "PreFSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedDeferred", new[] { "DefDrop", "DefSib", "DefCustomKeep", "DefSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedMeta", new[] { "MetaDrop", "MetaSib", "MetaCustomKeep", "MetaSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedMotionVectors", new[] { "MvDrop", "MvSib", "MvCustomKeep", "MvSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedSrpDefaultUnlit", new[] { "SrpDefDrop", "SrpDefSib", "SrpDefCustomKeep", "SrpDefSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedSubTagConflict", new[] { "SubTagUntaggedDrop", "SubTagCustomKeep", "SubTagSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedGrabLone", new[] { "GrabDrop", "GrabSub1Keep" }, new[] { "SubId" }),
            ("Probe/SubSel/MixedSrp", new[] { "SrpDrop0", "SrpKeep1", "SrpKeep2" }, new[] { "SubId" }),
        };

        foreach (var (name, passNames, extraTags) in specs)
        {
            var shortName = name.Substring(name.LastIndexOf('/') + 1);
            var p = "excluded." + shortName;
            var shader = Shader.Find(name);
            Row(p + ".found", shader != null);
            if (shader == null) continue;
            var mat = new Material(shader);
            Row(p + ".isSupported", shader.isSupported);
            Row(p + ".subshaderCount", shader.subshaderCount);
            Row(p + ".passCount", shader.passCount);
            Row(p + ".mat.passCount", mat.passCount);
            Row(p + ".queue", shader.renderQueue);
            Row(p + ".passCounts", string.Join(",", Enumerable.Range(0, shader.subshaderCount).Select(i => shader.GetPassCountInSubshader(i))));
            for (int s = 0; s < shader.subshaderCount; s++)
            {
                Row(p + ".sub" + s + ".SubId", shader.FindSubshaderTagValue(s, new ShaderTagId("SubId")));
                int pc = shader.GetPassCountInSubshader(s);
                for (int pi = 0; pi < pc; pi++)
                {
                    Row(p + ".sub" + s + ".p" + pi + ".LightMode", shader.FindPassTagValue(s, pi, new ShaderTagId("LightMode")));
                    Row(p + ".sub" + s + ".p" + pi + ".PassRole", shader.FindPassTagValue(s, pi, new ShaderTagId("PassRole")));
                }
            }
            foreach (var t in extraTags)
            {
                Row(p + ".tag." + t + ".noFb", mat.GetTag(t, false, "def"));
                Row(p + ".tag." + t + ".fb", mat.GetTag(t, true, "def"));
            }
            foreach (var pn in passNames)
                Row(p + ".findPass." + (pn.Length == 0 ? "<empty>" : pn), mat.FindPass(pn));
            if (shader.passCount > 0)
            {
                var passName0 = mat.GetPassName(0);
                Row(p + ".passName0", passName0);
                Row(p + ".findPass.roundTrip0", mat.FindPass(passName0));
                Row(p + ".activePass0.LightMode", shader.FindPassTagValue(0, new ShaderTagId("LightMode")));
                Row(p + ".activePass0.PassRole", shader.FindPassTagValue(0, new ShaderTagId("PassRole")));
            }
            Row(p + ".drawn", Drawn(mat));
            Object.DestroyImmediate(mat);
        }

        // Control: runnable SubShader tagged for another pipeline ("Alpha") with a device-excluded
        // Fallback (both ending at Fallback Off and ending at a missing Fallback name), probed
        // under built-in RP, "Alpha", and negative LOD.
        foreach (var (shortName, shaderName, ownPass) in new[]
        {
            ("PipeDeadFall", "Probe/SubSel/PipeDeadFall", "PipeDeadP0"),
            ("PipeDeadMissingFall", "Probe/SubSel/PipeDeadMissingFall", "PipeDeadMissingP0"),
        })
        {
            var pipeDead = Shader.Find(shaderName);
            Row("excluded." + shortName + ".found", pipeDead != null);
            if (pipeDead == null) continue;
            var prevPipe = Shader.globalRenderPipeline;
            var mat = new Material(pipeDead);
            try
            {
                Row("excluded." + shortName + ".isSupported", pipeDead.isSupported);
                Row("excluded." + shortName + ".subshaderCount", pipeDead.subshaderCount);
                Row("excluded." + shortName + ".passCounts", string.Join(",", Enumerable.Range(0, pipeDead.subshaderCount).Select(i => pipeDead.GetPassCountInSubshader(i))));
                foreach (var (label, pipe, lod) in new[]
                {
                    ("builtin", "", -1),
                    ("alpha", "Alpha", -1),
                    ("builtinNegLod", "", -2),
                    ("alphaNegLod", "Alpha", -2),
                })
                {
                    Shader.globalRenderPipeline = pipe;
                    pipeDead.maximumLOD = lod;
                    var p = "excluded." + shortName + "." + label;
                    Row(p + ".queue", pipeDead.renderQueue);
                    Row(p + ".passCount", pipeDead.passCount);
                    Row(p + ".mat.passCount", mat.passCount);
                    Row(p + ".tag.SubId.noFb", mat.GetTag("SubId", false, "def"));
                    Row(p + ".tag.SubId.fb", mat.GetTag("SubId", true, "def"));
                    Row(p + ".findPass." + ownPass, mat.FindPass(ownPass));
                    var passName0 = mat.GetPassName(0);
                    Row(p + ".passName0", passName0);
                    Row(p + ".findPass.roundTrip0", mat.FindPass(passName0));
                    Row(p + ".activePass0.LightMode", pipeDead.FindPassTagValue(0, new ShaderTagId("LightMode")));
                    Row(p + ".drawn", Drawn(mat));
                }
            }
            finally
            {
                pipeDead.maximumLOD = -1;
                Shader.globalRenderPipeline = prevPipe;
                Object.DestroyImmediate(mat);
            }
        }
    }
}
