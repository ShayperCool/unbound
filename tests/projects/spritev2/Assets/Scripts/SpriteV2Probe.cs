using System;
using System.Collections;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.U2D;

/// <summary>
/// Loads Sprite (classID 213) YAML assets using top-level serializedVersion: 2,
/// m_RD serializedVersion: 2 (with omitted newer fields and m_SourceSkin), and
/// m_VertexData serializedVersion: 2 on Unity 6000.0.71f1.
/// </summary>
public class SpriteV2Probe : MonoBehaviour
{
    const string Variable = "SPRITEV2_OUT";
    static StreamWriter s_Output;

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    static void Row(string key, string value)
    {
        var escaped = value.Replace("\\", "\\\\").Replace("\"", "\\\"");
        s_Output.Write("{\"k\":\"" + key + "\",\"v\":\"" + escaped + "\"}\n");
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("SpriteV2Probe").AddComponent<SpriteV2Probe>();
    }

    IEnumerator Start()
    {
        yield return null;
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        using (s_Output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            foreach (var name in new[] { "SpriteTopV2", "RdV2Same", "RdV2Minimal", "RdV2NoPhys", "RdV2SourceSkinEmpty", "RdV2SourceSkinPop" })
            {
                var sp = Resources.Load<Sprite>(name);
                Row(name + ".found", (sp != null).ToString());
                if (sp == null) continue;
                Row(name + ".name", sp.name);
                Row(name + ".texture", sp.texture != null ? sp.texture.name : "null");
                Row(name + ".rect", $"{F(sp.rect.x)},{F(sp.rect.y)},{F(sp.rect.width)},{F(sp.rect.height)}");
                Row(name + ".pivot", $"{F(sp.pivot.x)},{F(sp.pivot.y)}");
                Row(name + ".ppu", F(sp.pixelsPerUnit));
                Row(name + ".border", $"{F(sp.border.x)},{F(sp.border.y)},{F(sp.border.z)},{F(sp.border.w)}");
                Row(name + ".verts", sp.vertices.Length.ToString(CultureInfo.InvariantCulture));
                Row(name + ".tris", sp.triangles.Length.ToString(CultureInfo.InvariantCulture));
                Row(name + ".uv0", $"{F(sp.uv[0].x)},{F(sp.uv[0].y)}");
                Row(name + ".texRect", $"{F(sp.textureRect.x)},{F(sp.textureRect.y)},{F(sp.textureRect.width)},{F(sp.textureRect.height)}");
                Row(name + ".texRectOffset", $"{F(sp.textureRectOffset.x)},{F(sp.textureRectOffset.y)}");
                Row(name + ".physCount", sp.GetPhysicsShapeCount().ToString(CultureInfo.InvariantCulture));
                Row(name + ".bones", sp.GetBones().Length.ToString(CultureInfo.InvariantCulture));
                Row(name + ".bindPoses", sp.GetBindPoses().Length.ToString(CultureInfo.InvariantCulture));
                Row(name + ".secondary", sp.GetSecondaryTextureCount().ToString(CultureInfo.InvariantCulture));
                bool hasBw = sp.HasVertexAttribute(VertexAttribute.BlendWeight);
                bool hasBi = sp.HasVertexAttribute(VertexAttribute.BlendIndices);
                Row(name + ".hasBlendWeight", hasBw.ToString());
                Row(name + ".hasBlendIndices", hasBi.ToString());
                if (hasBw)
                {
                    var bw = sp.GetVertexAttribute<BoneWeight>(VertexAttribute.BlendWeight);
                    Row(name + ".bw1", $"{F(bw[1].weight0)},{F(bw[1].weight1)},{bw[1].boneIndex0},{bw[1].boneIndex1}");
                    Row(name + ".bw3", $"{F(bw[3].weight0)},{F(bw[3].weight1)},{bw[3].boneIndex0},{bw[3].boneIndex1}");
                }
            }
            s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
        }
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#endif
    }
}
