using System;
using System.Collections;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Records Shader.renderQueue and Shader.isSupported across supported shaders with and without
/// Queue tags, device-excluded SubShaders (with Fallback Off, Fallback shader, and fallback to
/// a later non-matching-pipeline SubShader), empty shaders, Hidden/InternalErrorShader, and
/// ShaderUtil.CreateShaderAsset inputs (including broken syntax) on Unity 6000.0.71f1.
/// </summary>
public class ShaderRenderQueueProbe : MonoBehaviour
{
    const string Variable = "SHADER_RENDERQUEUE_OUT";
    static StreamWriter s_Output;

    static void Row(string key, string value)
    {
        var escaped = value.Replace("\\", "\\\\").Replace("\"", "\\\"");
        s_Output.Write("{\"k\":\"" + key + "\",\"v\":\"" + escaped + "\"}\n");
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("ShaderRenderQueueProbe").AddComponent<ShaderRenderQueueProbe>();
    }

    IEnumerator Start()
    {
        yield return null;
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        using (s_Output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            var prevRp = Shader.globalRenderPipeline;
            try
            {
                Shader.globalRenderPipeline = "";
                foreach (var (label, name) in new[]
                {
                    ("errorShader", "Hidden/InternalErrorShader"),
                    ("explicitQueue", "Probe/RQ/ExplicitQueue"),
                    ("noQueue", "Probe/RQ/NoQueue"),
                    ("alphaTest", "Probe/RQ/AlphaTest"),
                    ("exclNoFall", "Probe/RQ/ExclNoFall"),
                    ("exclFallAlpha", "Probe/RQ/ExclFallAlpha"),
                    ("exclFirstOtherRP.builtin", "Probe/RQ/ExclFirstOtherRP"),
                    ("emptyDefault", "Probe/RQ/EmptyDefault"),
                    ("emptyFallOff", "Probe/RQ/EmptyFallOff"),
                    ("emptyFallAlpha", "Probe/RQ/EmptyFallAlpha"),
                })
                {
                    var sh = Shader.Find(name);
                    Row(label + ".found", (sh != null).ToString());
                    if (sh == null) continue;
                    var mat = new Material(sh);
                    Row(label + ".isSupported", sh.isSupported.ToString());
                    Row(label + ".renderQueue", sh.renderQueue.ToString());
                    Row(label + ".mat.renderQueue", mat.renderQueue.ToString());
                    Row(label + ".mat.rawRenderQueue", mat.rawRenderQueue.ToString());
                    UnityEngine.Object.DestroyImmediate(mat);
                }

                var err = Shader.Find("Hidden/InternalErrorShader");
                if (err != null)
                {
                    var errInfo = ShaderUtil.GetShaderInfo(err);
                    Row("errorShader.shaderInfo.supported", errInfo.supported.ToString());
                    var allErr = ShaderUtil.GetAllShaderInfo().FirstOrDefault(s => s.name == "Hidden/InternalErrorShader");
                    Row("errorShader.allShaderInfo.found", (allErr.name == "Hidden/InternalErrorShader").ToString());
                    Row("errorShader.allShaderInfo.supported", allErr.supported.ToString());
                }

                var exclOther = Shader.Find("Probe/RQ/ExclFirstOtherRP");
                if (exclOther != null)
                {
                    Shader.globalRenderPipeline = "OtherRP";
                    Row("exclFirstOtherRP.otherRP.renderQueue", exclOther.renderQueue.ToString());
                    Row("exclFirstOtherRP.otherRP.isSupported", exclOther.isSupported.ToString());
                    Shader.globalRenderPipeline = "";
                }

                foreach (var (label, src) in new[]
                {
                    ("dyn.explicit", "Shader \"Dyn/RQ/Explicit\" { SubShader { Tags { \"Queue\"=\"Transparent+5\" } Pass { } } }"),
                    ("dyn.noQueue", "Shader \"Dyn/RQ/NoQueue\" { SubShader { Pass { } } }"),
                    ("dyn.empty", "Shader \"Dyn/RQ/Empty\" { }"),
                    ("dyn.emptyFallOff", "Shader \"Dyn/RQ/EmptyFallOff\" { Fallback Off }"),
                    ("dyn.broken", "Shader \"Dyn/RQ/Broken\" { SubShader { Tags { \"Queue\"=\"Overlay\" } Pass { BROKEN"),
                })
                {
                    var sh = ShaderUtil.CreateShaderAsset(src);
                    Row(label + ".found", (sh != null).ToString());
                    if (sh != null)
                        Row(label + ".renderQueue", sh.renderQueue.ToString());
                }
            }
            finally
            {
                Shader.globalRenderPipeline = prevRp;
            }
            s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
        }
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#endif
    }
}
