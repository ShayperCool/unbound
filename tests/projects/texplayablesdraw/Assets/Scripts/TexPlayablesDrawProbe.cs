using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Experimental.Playables;
using UnityEngine.Playables;
using UnityEngine.Rendering;

/// <summary>
/// Measures Experimental.Playables.TexturePlayableOutput drawing (CameraPlayable,
/// MaterialEffectPlayable, TextureMixerPlayable, TexturePlayableOutput) against Unity 6000.0.71f1.
/// </summary>
public class TexPlayablesDrawProbe : MonoBehaviour
{
    const string OutVar = "TEXPLAYABLES_DRAW_OUT";
    readonly List<string> m_Rows = new List<string>();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();

    static string Esc(string s) => s == null ? "" : s
        .Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    void RecStr(string k, string v) => m_Rows.Add($"{{\"k\":\"{Esc(k)}\",\"v\":\"{Esc(v)}\"}}");
    void RecBool(string k, bool v) => m_Rows.Add($"{{\"k\":\"{Esc(k)}\",\"v\":{(v ? "true" : "false")}}}");

    static string FmtColor(Color c) => string.Format(CultureInfo.InvariantCulture,
        "{0:0.000},{1:0.000},{2:0.000},{3:0.000}", c.r, c.g, c.b, c.a);

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        var go = new GameObject("TexPlayablesDrawProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<TexPlayablesDrawProbe>();
    }

    RenderTexture MakeRt(int w, int h, RenderTextureFormat fmt = RenderTextureFormat.ARGB32)
    {
        var rt = new RenderTexture(w, h, 0, fmt) { filterMode = FilterMode.Point };
        rt.Create();
        m_Owned.Add(rt);
        return rt;
    }

    static void FillRt(RenderTexture rt, Color c)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        GL.Clear(true, true, c);
        RenderTexture.active = prev;
    }

    static void FillTopBottom(RenderTexture rt, Color bottomColor, Color topColor)
    {
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBA32, false, false);
        for (int y = 0; y < rt.height; y++)
            for (int x = 0; x < rt.width; x++)
                tex.SetPixel(x, y, y < rt.height / 2 ? bottomColor : topColor);
        tex.Apply(false, false);
        Graphics.Blit(tex, rt);
        DestroyImmediate(tex);
    }

    static (Color bot, Color top) ReadBotTop(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBAFloat, false, true);
        tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        tex.Apply(false, false);
        var bot = tex.GetPixel(rt.width / 2, 1);
        var top = tex.GetPixel(rt.width / 2, rt.height - 2);
        DestroyImmediate(tex);
        RenderTexture.active = prev;
        return (bot, top);
    }

    Color ReadCenter(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBAFloat, false, true);
        tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        tex.Apply(false, false);
        var c = tex.GetPixel(rt.width / 2, rt.height / 2);
        DestroyImmediate(tex);
        RenderTexture.active = prev;
        return c;
    }

    IEnumerator Start()
    {
        int exitCode = 0;
        try
        {
            yield return RunAll();
            RecBool("complete", true);
            var outDir = Environment.GetEnvironmentVariable(OutVar);
            Directory.CreateDirectory(outDir);
            File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), m_Rows, new UTF8Encoding(false));
        }
        finally
        {
            RenderTexture.active = null;
            foreach (var o in m_Owned)
                if (o != null) DestroyImmediate(o);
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
        yield return null;

        var rtCamA = MakeRt(8, 8);
        var rtCamB = MakeRt(8, 8);
        var rtSmall = MakeRt(4, 4);
        var rtNever = MakeRt(8, 8);
        var rtOut8 = MakeRt(8, 8);
        var rtOut16 = MakeRt(16, 16);
        var rtOutFloat = MakeRt(8, 8, RenderTextureFormat.ARGBFloat);
        var rtSentinel = MakeRt(4, 4);

        var camAGo = new GameObject("CamA"); m_Owned.Add(camAGo);
        var camA = camAGo.AddComponent<Camera>();
        camA.enabled = false;
        camA.clearFlags = CameraClearFlags.SolidColor;
        camA.backgroundColor = Color.green;
        camA.targetTexture = rtCamA;

        var camBGo = new GameObject("CamB"); m_Owned.Add(camBGo);
        var camB = camBGo.AddComponent<Camera>();
        camB.enabled = false;
        camB.clearFlags = CameraClearFlags.SolidColor;
        camB.backgroundColor = Color.blue;
        camB.targetTexture = rtCamB;

        var camNoRtGo = new GameObject("CamNoRt"); m_Owned.Add(camNoRtGo);
        var camNoRt = camNoRtGo.AddComponent<Camera>();
        camNoRt.enabled = false;
        camNoRt.targetTexture = null;

        var camSmallGo = new GameObject("CamSmall"); m_Owned.Add(camSmallGo);
        var camSmall = camSmallGo.AddComponent<Camera>();
        camSmall.enabled = false;
        camSmall.clearFlags = CameraClearFlags.SolidColor;
        camSmall.backgroundColor = Color.red;
        camSmall.targetTexture = rtSmall;

        var camNeverGo = new GameObject("CamNever"); m_Owned.Add(camNeverGo);
        var camNever = camNeverGo.AddComponent<Camera>();
        camNever.enabled = false;
        camNever.targetTexture = rtNever;

        var effShader = Shader.Find("Hidden/TexPlayableEffect");
        var matTint = new Material(effShader);
        matTint.SetColor("_Tint", new Color(0.5f, 1.0f, 0.5f, 1.0f));
        m_Owned.Add(matTint);

        var matTint2 = new Material(effShader);
        matTint2.SetColor("_Tint", new Color(0.5f, 0.5f, 1.0f, 1.0f));
        m_Owned.Add(matTint2);

        // Render camA, camB, camSmall once, then overwrite their targetTextures with known solid
        // colors (proving CameraPlayable copies targetTexture without re-rendering the camera).
        camA.Render();
        camB.Render();
        camSmall.Render();

        FillRt(rtCamA, new Color(0.8f, 0.2f, 0.4f, 1.0f));
        FillRt(rtCamB, new Color(0.2f, 0.8f, 0.6f, 0.5f));
        FillRt(rtSmall, new Color(0.4f, 0.6f, 0.8f, 1.0f));
        FillRt(rtNever, new Color(0.9f, 0.5f, 0.1f, 1.0f));
        FillRt(rtSentinel, new Color(0.1f, 0.2f, 0.3f, 1.0f));

        // --- 1. CameraPlayable -> TexturePlayableOutput ---
        {
            var g = PlayableGraph.Create("CamDraw");
            try
            {
                var cp = CameraPlayable.Create(g, camA);
                var output = TexturePlayableOutput.Create(g, "Out", rtOut8);
                output.SetSourcePlayable(cp);

                // Same-size ARGB32 target (copies camA.targetTexture without rendering camA)
                FillRt(rtOut8, Color.magenta);
                RenderTexture.active = rtSentinel;
                g.Evaluate();
                RecBool("cam.preservesActive", RenderTexture.active == rtSentinel);
                RenderTexture.active = null;
                RecStr("cam.sameSize", FmtColor(ReadCenter(rtOut8)));

                // Disabled camera that had targetTexture set in this frame but never called Render()
                var cpNever = CameraPlayable.Create(g, camNever);
                output.SetSourcePlayable(cpNever);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("cam.neverRendered", FmtColor(ReadCenter(rtOut8)));

                output.SetSourcePlayable(cp);

                // Different-size target (8x8 -> 16x16 blit)
                output.SetTarget(rtOut16);
                FillRt(rtOut16, Color.magenta);
                RenderTexture.active = rtSentinel;
                g.Evaluate();
                RecBool("cam.diffSizePreservesActive", RenderTexture.active == rtSentinel);
                RenderTexture.active = null;
                RecStr("cam.diffSize", FmtColor(ReadCenter(rtOut16)));

                // Different-format target (ARGB32 -> ARGBFloat)
                output.SetTarget(rtOutFloat);
                FillRt(rtOutFloat, Color.magenta);
                g.Evaluate();
                RecStr("cam.diffFormat", FmtColor(ReadCenter(rtOutFloat)));

                // Camera with targetTexture == null -> keeps previous cached temp RT
                output.SetTarget(rtOut8);
                FillRt(rtOut8, Color.magenta);
                cp.SetCamera(camNoRt);
                g.Evaluate();
                RecStr("cam.noTargetRt", FmtColor(ReadCenter(rtOut8)));

                // Camera == null after valid -> keeps previous cached temp RT
                cp.SetCamera(camA);
                g.Evaluate();
                FillRt(rtOut8, Color.magenta);
                cp.SetCamera(null);
                g.Evaluate();
                RecStr("cam.setNullAfterValid", FmtColor(ReadCenter(rtOut8)));

                // Fresh CameraPlayable with camera == null -> never had temp RT -> ForceCleared
                var cpNull = CameraPlayable.Create(g, null);
                output.SetSourcePlayable(cpNull);
                FillRt(rtOut8, Color.magenta);
                RenderTexture.active = rtSentinel;
                g.Evaluate();
                RecBool("cam.freshNullPreservesActive", RenderTexture.active == rtSentinel);
                RenderTexture.active = null;
                RecStr("cam.freshNull", FmtColor(ReadCenter(rtOut8)));

                // Null source playable -> target left untouched
                output.SetSourcePlayable(Playable.Null);
                FillRt(rtOut8, new Color(0.75f, 0.25f, 0.5f, 1.0f));
                g.Evaluate();
                RecStr("output.nullSource", FmtColor(ReadCenter(rtOut8)));

                // Null target -> no crash
                output.SetSourcePlayable(cp);
                output.SetTarget(null);
                g.Evaluate();
                RecBool("output.nullTargetOk", true);

                // Paused root node
                cp.SetCamera(camA);
                var cpPaused = CameraPlayable.Create(g, camA);
                cpPaused.Pause();
                output.SetTarget(rtOut8);
                output.SetSourcePlayable(cpPaused);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("cam.pausedRoot", FmtColor(ReadCenter(rtOut8)));
            }
            finally { g.Destroy(); }
        }

        // --- 2. MaterialEffectPlayable ---
        {
            var g = PlayableGraph.Create("MatEffect");
            try
            {
                var cpA = CameraPlayable.Create(g, camA);
                var cpB = CameraPlayable.Create(g, camB);
                var eff = MaterialEffectPlayable.Create(g, matTint, 0);
                eff.SetInputCount(1);
                g.Connect(cpA, 0, eff, 0);
                var output = TexturePlayableOutput.Create(g, "Out", rtOut8);
                output.SetSourcePlayable(eff);

                // Explicit pass 0 (tint 0.5, 1.0, 0.5 on 0.8, 0.2, 0.4, 1.0 -> 0.4, 0.2, 0.2, 1.0)
                FillRt(rtOut8, Color.magenta);
                RenderTexture.active = rtSentinel;
                g.Evaluate();
                RecBool("mat.preservesActive", RenderTexture.active == rtSentinel);
                RenderTexture.active = null;
                RecStr("mat.pass0", FmtColor(ReadCenter(rtOut8)));

                // Explicit pass 1 with 2 connected inputs (tests multi-input binding to _MainTex & _SecondTex)
                eff.SetInputCount(2);
                g.Connect(cpB, 0, eff, 1);
                eff.SetPass(1);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mat.twoInputsPass1", FmtColor(ReadCenter(rtOut8)));

                // Default pass = -1 (runs all passes: pass 0 then pass 1)
                eff.SetPass(-1);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mat.passAll", FmtColor(ReadCenter(rtOut8)));

                // Chained MaterialEffectPlayable -> MaterialEffectPlayable
                var cpA2 = CameraPlayable.Create(g, camA);
                var eff1 = MaterialEffectPlayable.Create(g, matTint, 0);
                eff1.SetInputCount(1);
                g.Connect(cpA2, 0, eff1, 0);
                var eff2 = MaterialEffectPlayable.Create(g, matTint2, 0);
                eff2.SetInputCount(1);
                g.Connect(eff1, 0, eff2, 0);
                output.SetSourcePlayable(eff2);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mat.chained", FmtColor(ReadCenter(rtOut8)));

                // Null material on fresh MaterialEffectPlayable
                var cpA3 = CameraPlayable.Create(g, camA);
                var effNull = MaterialEffectPlayable.Create(g, null, 0);
                effNull.SetInputCount(1);
                g.Connect(cpA3, 0, effNull, 0);
                output.SetSourcePlayable(effNull);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mat.nullMaterial", FmtColor(ReadCenter(rtOut8)));

                // Material with no texture properties (Unlit/Color) -> returns early -> ForceClear
                var matNoTex = new Material(Shader.Find("Unlit/Color"));
                matNoTex.color = Color.yellow;
                m_Owned.Add(matNoTex);
                var cpA4 = CameraPlayable.Create(g, camA);
                var effNoTex = MaterialEffectPlayable.Create(g, matNoTex, 0);
                effNoTex.SetInputCount(1);
                g.Connect(cpA4, 0, effNoTex, 0);
                output.SetSourcePlayable(effNoTex);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mat.noTexProps", FmtColor(ReadCenter(rtOut8)));
            }
            finally { g.Destroy(); }
        }

        // --- 3. TextureMixerPlayable ---
        {
            var g = PlayableGraph.Create("TexMixer");
            try
            {
                var cpA = CameraPlayable.Create(g, camA);       // (0.8, 0.2, 0.4, 1.0)
                var cpB = CameraPlayable.Create(g, camB);       // (0.2, 0.8, 0.6, 0.5)
                var cpSmall = CameraPlayable.Create(g, camSmall); // (0.4, 0.6, 0.8, 1.0), 4x4
                var mixer = TextureMixerPlayable.Create(g);
                g.Connect(cpA, 0, mixer, 0);
                g.Connect(cpB, 0, mixer, 1);
                var output = TexturePlayableOutput.Create(g, "Out", rtOut8);
                output.SetSourcePlayable(mixer);

                // (1, 0)
                mixer.SetInputWeight(0, 1f);
                mixer.SetInputWeight(1, 0f);
                FillRt(rtOut8, Color.magenta);
                RenderTexture.active = rtSentinel;
                g.Evaluate();
                RecBool("mix.preservesActive", RenderTexture.active == rtSentinel);
                RenderTexture.active = null;
                RecStr("mix.w10", FmtColor(ReadCenter(rtOut8)));

                // (0, 1) — note cpB has alpha = 0.5, Compositing multiplies by mainCol.a!
                mixer.SetInputWeight(0, 0f);
                mixer.SetInputWeight(1, 1f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.w01", FmtColor(ReadCenter(rtOut8)));

                // (0.5, 0.5) — tests both weights + cpB alpha = 0.5
                mixer.SetInputWeight(0, 0.5f);
                mixer.SetInputWeight(1, 0.5f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.w5050", FmtColor(ReadCenter(rtOut8)));

                // (0.25, 0.75)
                mixer.SetInputWeight(0, 0.25f);
                mixer.SetInputWeight(1, 0.75f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.w2575", FmtColor(ReadCenter(rtOut8)));

                // Single active input with weight 0.5 (other weight 0) -> does weight scale output?
                mixer.SetInputWeight(0, 0.5f);
                mixer.SetInputWeight(1, 0f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.singleHalfWeight", FmtColor(ReadCenter(rtOut8)));

                // Unnormalized (1, 1)
                mixer.SetInputWeight(0, 1f);
                mixer.SetInputWeight(1, 1f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.w11", FmtColor(ReadCenter(rtOut8)));

                // Paused second input skipped even with weight 0.5
                cpB.Pause();
                mixer.SetInputWeight(0, 0.5f);
                mixer.SetInputWeight(1, 0.5f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.secondPaused", FmtColor(ReadCenter(rtOut8)));
                cpB.Play();

                // 3 active inputs: only first 2 active inputs mixed
                mixer.SetInputCount(3);
                g.Connect(cpSmall, 0, mixer, 2);
                mixer.SetInputWeight(0, 0.25f);
                mixer.SetInputWeight(1, 0.5f);
                mixer.SetInputWeight(2, 1.0f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.threeInputs", FmtColor(ReadCenter(rtOut8)));

                // All weights 0 after valid render -> what does mixer output?
                mixer.SetInputWeight(0, 0f);
                mixer.SetInputWeight(1, 0f);
                mixer.SetInputWeight(2, 0f);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.zeroAfterValid", FmtColor(ReadCenter(rtOut8)));

                // Fresh mixer with all weights 0 -> ForceClear
                var cpA4 = CameraPlayable.Create(g, camA);
                var mixerZero = TextureMixerPlayable.Create(g);
                g.Connect(cpA4, 0, mixerZero, 0);
                mixerZero.SetInputWeight(0, 0f);
                output.SetSourcePlayable(mixerZero);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.freshZero", FmtColor(ReadCenter(rtOut8)));

                // Different input sizes (4x4 + 8x8 -> max 8x8)
                var cpSmall2 = CameraPlayable.Create(g, camSmall);
                var cpA5 = CameraPlayable.Create(g, camA);
                var mixerSizes = TextureMixerPlayable.Create(g);
                g.Connect(cpSmall2, 0, mixerSizes, 0);
                g.Connect(cpA5, 0, mixerSizes, 1);
                mixerSizes.SetInputWeight(0, 0.5f);
                mixerSizes.SetInputWeight(1, 0.5f);
                output.SetSourcePlayable(mixerSizes);
                FillRt(rtOut8, Color.magenta);
                g.Evaluate();
                RecStr("mix.diffSizes", FmtColor(ReadCenter(rtOut8)));
            }
            finally { g.Destroy(); }
        }

        // --- 4. PlayableGraph.Play() automatic player-loop evaluation ---
        {
            var g = PlayableGraph.Create("PlayerLoopTex");
            try
            {
                var cp = CameraPlayable.Create(g, camA);
                var output = TexturePlayableOutput.Create(g, "Out", rtOut8);
                output.SetSourcePlayable(cp);
                FillRt(rtOut8, Color.magenta);
                g.Play();
                yield return null;
                yield return null;
                RecStr("loop.playing", FmtColor(ReadCenter(rtOut8)));
            }
            finally { g.Destroy(); }
        }

        // --- 5. Metal-specific DefaultFormat.LDR (BGRA) and top-down Y-orientation checks ---
        if (SystemInfo.graphicsDeviceType == GraphicsDeviceType.Metal)
        {
            var rtDefA = MakeRt(8, 8, RenderTextureFormat.Default);
            var rtDefB = MakeRt(8, 8, RenderTextureFormat.Default);
            var rtDefOut8 = MakeRt(8, 8, RenderTextureFormat.Default);
            var rtDefOut16 = MakeRt(16, 16, RenderTextureFormat.Default);

            FillRt(rtDefA, new Color(0.8f, 0.2f, 0.4f, 1.0f));
            var camDefA = new GameObject("CamDefA").AddComponent<Camera>(); m_Owned.Add(camDefA.gameObject);
            camDefA.enabled = false;
            camDefA.targetTexture = rtDefA;
            var camDefB = new GameObject("CamDefB").AddComponent<Camera>(); m_Owned.Add(camDefB.gameObject);
            camDefB.enabled = false;
            camDefB.targetTexture = rtDefB;

            // Default (B8G8R8A8_SRGB) targets preserve RGB without channel swap on both same-size copy and resize blit.
            var gDef = PlayableGraph.Create("MetalDefaultFmt");
            try
            {
                var cp = CameraPlayable.Create(gDef, camDefA);
                var output = TexturePlayableOutput.Create(gDef, "Out", rtDefOut8);
                output.SetSourcePlayable(cp);
                FillRt(rtDefOut8, Color.magenta);
                gDef.Evaluate();
                RecStr("metal.defaultFmt.camSame", FmtColor(ReadCenter(rtDefOut8)));

                output.SetTarget(rtDefOut16);
                FillRt(rtDefOut16, Color.magenta);
                gDef.Evaluate();
                RecStr("metal.defaultFmt.camDiff", FmtColor(ReadCenter(rtDefOut16)));
            }
            finally { gDef.Destroy(); }

            // Non-uniform top/bottom targets verify Y-orientation across CameraPlayable, MaterialEffectPlayable, and TextureMixerPlayable.
            FillTopBottom(rtDefA, new Color(0.8f, 0.1f, 0.2f, 1.0f), new Color(0.1f, 0.8f, 0.3f, 1.0f));
            FillTopBottom(rtDefB, new Color(0.2f, 0.2f, 0.9f, 1.0f), new Color(0.9f, 0.9f, 0.1f, 1.0f));

            var gOrient = PlayableGraph.Create("MetalOrient");
            try
            {
                var cpCam = CameraPlayable.Create(gOrient, camDefA);
                var output = TexturePlayableOutput.Create(gOrient, "Out", rtDefOut8);
                output.SetSourcePlayable(cpCam);
                gOrient.Evaluate();
                var (cb, ct) = ReadBotTop(rtDefOut8);
                RecStr("metal.orient.camSame.bot", FmtColor(cb));
                RecStr("metal.orient.camSame.top", FmtColor(ct));

                output.SetTarget(rtDefOut16);
                gOrient.Evaluate();
                var (cdb, cdt) = ReadBotTop(rtDefOut16);
                RecStr("metal.orient.camDiff.bot", FmtColor(cdb));
                RecStr("metal.orient.camDiff.top", FmtColor(cdt));

                var cpMat = CameraPlayable.Create(gOrient, camDefA);
                var eff = MaterialEffectPlayable.Create(gOrient, matTint, 0);
                eff.SetInputCount(1);
                gOrient.Connect(cpMat, 0, eff, 0);
                output.SetSourcePlayable(eff);
                output.SetTarget(rtDefOut8);
                gOrient.Evaluate();
                var (mb, mt) = ReadBotTop(rtDefOut8);
                RecStr("metal.orient.matSame.bot", FmtColor(mb));
                RecStr("metal.orient.matSame.top", FmtColor(mt));

                output.SetTarget(rtDefOut16);
                gOrient.Evaluate();
                var (mdb, mdt) = ReadBotTop(rtDefOut16);
                RecStr("metal.orient.matDiff.bot", FmtColor(mdb));
                RecStr("metal.orient.matDiff.top", FmtColor(mdt));

                var cpMixA = CameraPlayable.Create(gOrient, camDefA);
                var cpMixB = CameraPlayable.Create(gOrient, camDefB);
                var mix = TextureMixerPlayable.Create(gOrient);
                gOrient.Connect(cpMixA, 0, mix, 0);
                gOrient.Connect(cpMixB, 0, mix, 1);
                mix.SetInputWeight(0, 0.5f);
                mix.SetInputWeight(1, 0.5f);
                output.SetSourcePlayable(mix);
                output.SetTarget(rtDefOut8);
                gOrient.Evaluate();
                var (xb, xt) = ReadBotTop(rtDefOut8);
                RecStr("metal.orient.mixSame.bot", FmtColor(xb));
                RecStr("metal.orient.mixSame.top", FmtColor(xt));

                output.SetTarget(rtDefOut16);
                gOrient.Evaluate();
                var (xdb, xdt) = ReadBotTop(rtDefOut16);
                RecStr("metal.orient.mixDiff.bot", FmtColor(xdb));
                RecStr("metal.orient.mixDiff.top", FmtColor(xdt));
            }
            finally { gOrient.Destroy(); }
        }
    }
}
