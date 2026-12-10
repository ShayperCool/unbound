using System;
using System.IO;
using UnityEditor;
using UnityEngine;

/// <summary>
/// On the third frame, records ShaderLab case-insensitive declaration/metadata/drawing and
/// 1D texture sampling (`sampler1D` / `tex1D*`) into values.jsonl in $SHADERLAB_1D_OUT
/// (tests/value_probe.py).
/// </summary>
public class ShaderLab1DProbe : MonoBehaviour
{
    static StreamWriter output;
    static string s_Directory;

    static void Row(string key, string value) =>
        output.Write("{\"k\":\"" + key + "\",\"v\":\"" + value + "\"}\n");

    static void RowInt(string key, int value) =>
        output.Write("{\"k\":\"" + key + "\",\"v\":" + value + "}\n");

    static void RowBool(string key, bool value) =>
        output.Write("{\"k\":\"" + key + "\",\"v\":" + (value ? "true" : "false") + "}\n");

    static string Draw(Material material)
    {
        var previous = RenderTexture.active;
        var target = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
        Graphics.Blit(null, target, material);
        RenderTexture.active = target;
        var read = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
        read.ReadPixels(new Rect(0, 0, 4, 4), 0, 0);
        read.Apply();
        RenderTexture.active = previous;
        target.Release();
        Color32 b = read.GetPixel(1, 1);
        return b.r + " " + b.g + " " + b.b + " " + b.a;
    }

    static Texture2D MakeFourRowTexture(FilterMode filterMode)
    {
        // 4x4 linear texture with 4 distinct rows:
        // y=0: red ramp, y=1: green ramp, y=2: blue ramp, y=3: yellow ramp.
        var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false, true)
        {
            filterMode = filterMode,
            wrapMode = TextureWrapMode.Clamp,
        };
        byte[] levels = { 64, 128, 192, 255 };
        var pixels = new Color32[16];
        for (int x = 0; x < 4; x++)
        {
            byte v = levels[x];
            pixels[0 * 4 + x] = new Color32(v, 0, 0, 255);
            pixels[1 * 4 + x] = new Color32(0, v, 0, 255);
            pixels[2 * 4 + x] = new Color32(0, 0, v, 255);
            pixels[3 * 4 + x] = new Color32(v, v, 0, 255);
        }
        tex.SetPixels32(pixels);
        tex.Apply(false);
        return tex;
    }

    static Texture2D MakeRamp1Row(FilterMode filterMode)
    {
        var tex = new Texture2D(4, 1, TextureFormat.RGBA32, false, true)
        {
            filterMode = filterMode,
            wrapMode = TextureWrapMode.Clamp,
        };
        tex.SetPixels32(new[]
        {
            new Color32(40, 20, 10, 255),
            new Color32(100, 80, 40, 255),
            new Color32(180, 160, 100, 255),
            new Color32(250, 240, 200, 255),
        });
        tex.Apply(false);
        return tex;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        s_Directory = Environment.GetEnvironmentVariable("SHADERLAB_1D_OUT");
        if (!string.IsNullOrEmpty(s_Directory)) new GameObject("probe").AddComponent<ShaderLab1DProbe>();
    }

    void Update()
    {
        if (Time.frameCount < 3) return;
        enabled = false;
        string dir = s_Directory;
        try
        {
            Directory.CreateDirectory(dir);
            using (output = new StreamWriter(Path.Combine(dir, "values.jsonl")))
            {
                // 1. Lowercase ShaderLab keywords and property types
                var lower = Shader.Find("Probe/LowerCase");
                RowBool("lower.found", lower != null);
                if (lower != null)
                {
                    Row("lower.name", lower.name);
                    RowInt("lower.queue", lower.renderQueue);
                    RowInt("lower.propCount", lower.GetPropertyCount());
                    for (int i = 0; i < lower.GetPropertyCount(); i++)
                        Row("lower.prop." + i, lower.GetPropertyName(i) + ":" + lower.GetPropertyType(i));
                    var mat = new Material(lower);
                    Row("lower.passName", mat.GetPassName(0));
                    Row("lower.draw.default", Draw(mat));
                    mat.SetColor("_Tint", new Color(1.0f, 0.5f, 0.25f, 1.0f));
                    mat.SetFloat("_Scale", 0.5f);
                    Row("lower.draw.override", Draw(mat));
                }

                // 2. Uppercase ShaderLab keywords
                var upper = Shader.Find("Probe/FallbackTarget");
                RowBool("upper.found", upper != null);
                if (upper != null)
                {
                    Row("upper.name", upper.name);
                    Row("upper.draw", Draw(new Material(upper)));
                }

                // 3. sampler1D / tex1D* with 4x4 distinct-row texture and 4x1 ramp
                var s1d = Shader.Find("Probe/Sampler1D");
                RowBool("s1d.found", s1d != null);
                if (s1d != null)
                {
                    var mat = new Material(s1d);
                    // Default unbound textures ("white" and "black")
                    mat.SetFloat("_U", 0.5f);
                    mat.SetInt("_Mode", 0);
                    Row("s1d.default.white", Draw(mat));
                    mat.SetInt("_Mode", 6);
                    Row("s1d.default.black", Draw(mat));

                    var fourPoint = MakeFourRowTexture(FilterMode.Point);
                    var fourBilinear = MakeFourRowTexture(FilterMode.Bilinear);
                    var rampPoint = MakeRamp1Row(FilterMode.Point);
                    var rampBilinear = MakeRamp1Row(FilterMode.Bilinear);

                    float[] us = { 0.125f, 0.375f, 0.625f, 0.875f };
                    mat.SetTexture("_Ramp", fourPoint);
                    mat.SetInt("_Mode", 0);
                    for (int i = 0; i < us.Length; i++)
                    {
                        mat.SetFloat("_U", us[i]);
                        Row("s1d.four.point." + i, Draw(mat));
                    }

                    mat.SetTexture("_Ramp", fourBilinear);
                    mat.SetInt("_Mode", 0);
                    mat.SetFloat("_U", 0.125f);
                    Row("s1d.four.bilinear.0", Draw(mat));
                    mat.SetFloat("_U", 0.5f);
                    Row("s1d.four.bilinear.mid", Draw(mat));

                    mat.SetTexture("_Ramp", rampPoint);
                    for (int i = 0; i < us.Length; i++)
                    {
                        mat.SetFloat("_U", us[i]);
                        Row("s1d.ramp.point." + i, Draw(mat));
                    }

                    mat.SetTexture("_Ramp", rampBilinear);
                    mat.SetFloat("_U", 0.5f);
                    Row("s1d.ramp.bilinear.mid", Draw(mat));

                    // All tex1D* helper variants at u=0.625 with 4x1 point ramp, plus vertex tex1Dlod
                    mat.SetTexture("_Ramp", rampPoint);
                    mat.SetFloat("_U", 0.625f);
                    string[] modes = { "tex1D", "tex1Dlod", "tex1Dbias", "tex1Dgrad", "tex1D_dxdy", "tex1Dproj4" };
                    for (int m = 0; m < modes.Length; m++)
                    {
                        mat.SetInt("_Mode", m);
                        Row("s1d.op." + modes[m], Draw(mat));
                    }
                    mat.SetInt("_Mode", 7);
                    Row("s1d.op.vertTex1Dlod", Draw(mat));
                }

                output.Write("{\"k\":\"complete\",\"v\":true}\n");
            }
            EditorApplication.Exit(0);
        }
        catch (Exception exception) { Debug.LogException(exception); EditorApplication.Exit(1); }
    }
}
