using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Records imported Texture2D metadata and GPU-sampled pixel colour for TextureImporter .meta
/// files (serializedVersion >= 4) whose platformSettings list is empty or omits
/// DefaultTexturePlatform, along with overridden and legacy-*Set controls.
/// </summary>
public class TextureEmptyPlatformProbe : MonoBehaviour
{
    const string Variable = "TEXTUREEMPTYPLATFORM_OUT";

    static readonly string[] Names =
    {
        "EmptyV13",
        "EmptyV7",
        "NoDefaultEntry",
        "ControlOverriddenAlpha8",
        "ControlLegacySetFlags",
    };

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("TextureEmptyPlatformProbe").AddComponent<TextureEmptyPlatformProbe>();
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        using (var output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            var rt = new RenderTexture(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            var readback = new Texture2D(4, 4, TextureFormat.RGBA32, false, false);
            try
            {
                foreach (var name in Names)
                {
                    var path = "Assets/Textures/" + name + ".png";
                    var tex = AssetDatabase.LoadAssetAtPath<Texture2D>(path);
                    if (tex == null)
                    {
                        WriteString(output, name + "/meta", "null");
                        continue;
                    }
                    WriteString(output, name + "/meta",
                        "size " + tex.width + "x" + tex.height
                        + " format " + tex.format
                        + " srgb " + tex.isDataSRGB
                        + " mips " + tex.mipmapCount);

                    RenderTexture.active = rt;
                    GL.Clear(true, true, Color.magenta);
                    Graphics.Blit(tex, rt);
                    readback.ReadPixels(new Rect(0, 0, 4, 4), 0, 0, false);
                    readback.Apply(false);
                    RenderTexture.active = null;
                    Color32 px = readback.GetPixel(2, 2);
                    WriteInt(output, name + "/gpu_r", px.r);
                    WriteInt(output, name + "/gpu_g", px.g);
                    WriteInt(output, name + "/gpu_b", px.b);
                    WriteInt(output, name + "/gpu_a", px.a);
                }
            }
            catch (Exception e)
            {
                WriteString(output, "aborted", e.GetType().FullName + ": " + e.Message);
            }
            finally
            {
                RenderTexture.active = null;
                DestroyImmediate(readback);
                DestroyImmediate(rt);
            }
            output.Write("{\"k\":\"complete\",\"v\":true}\n");
        }
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#endif
    }

    static void WriteString(StreamWriter output, string key, string value)
    {
        var escaped = value.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
        output.Write("{\"k\":\"" + key + "\",\"v\":\"" + escaped + "\"}\n");
    }

    static void WriteInt(StreamWriter output, string key, int value) =>
        output.Write("{\"k\":\"" + key + "\",\"v\":" + value + "}\n");
}
