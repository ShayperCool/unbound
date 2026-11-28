using System;
using System.Collections;
using System.IO;
using System.Text;
using UnityEngine;

/// <summary>
/// Measures which built-in, hidden, editor-only, non-shader built-in, missing, and project
/// shaders Shader.Find returns in Play mode. Writes values.jsonl into SHADER_FIND_OUT and exits.
/// </summary>
public sealed class ShaderFindProbe : MonoBehaviour
{
    static readonly (string Group, string Name)[] Cases =
    {
        // Built-in public shaders (unity_builtin_extra & unity default resources)
        ("builtin_public", "Standard"),
        ("builtin_public", "Standard (Specular setup)"),
        ("builtin_public", "Unlit/Color"),
        ("builtin_public", "Unlit/Texture"),
        ("builtin_public", "Unlit/Transparent"),
        ("builtin_public", "UI/Default"),
        ("builtin_public", "UI/Default Font"),
        ("builtin_public", "Sprites/Default"),
        ("builtin_public", "Sprites/Mask"),
        ("builtin_public", "Sprites/Diffuse"),
        ("builtin_public", "GUI/Text Shader"),
        ("builtin_public", "Skybox/Procedural"),
        ("builtin_public", "Skybox/Cubemap"),
        ("builtin_public", "Particles/Standard Unlit"),
        ("builtin_public", "Particles/Standard Surface"),
        ("builtin_public", "Legacy Shaders/Diffuse"),
        ("builtin_public", "Mobile/Diffuse"),
        ("builtin_public", "Nature/SpeedTree8"),
        ("builtin_public", "Nature/SpeedTree9"),

        // Built-in Hidden/ shaders (unity_builtin_extra & unity default resources)
        ("builtin_hidden", "Hidden/InternalErrorShader"),
        ("builtin_hidden", "Hidden/Internal-Colored"),
        ("builtin_hidden", "Hidden/Internal-Clear"),
        ("builtin_hidden", "Hidden/Internal-Loading"),
        ("builtin_hidden", "Hidden/FrameDebuggerRenderTargetDisplay"),
        ("builtin_hidden", "Hidden/BlitCopy"),
        ("builtin_hidden", "Hidden/BlitCopyDepth"),
        ("builtin_hidden", "Hidden/BlitCopyWithDepth"),
        ("builtin_hidden", "Hidden/Internal-UIRDefault"),
        ("builtin_hidden", "Hidden/Internal-UIRDefaultWorld"),
        ("builtin_hidden", "Hidden/Internal-ScreenSpaceShadows"),
        ("builtin_hidden", "Hidden/Internal-StencilWrite"),
        ("builtin_hidden", "Hidden/Internal-DepthNormalsTexture"),
        ("builtin_hidden", "Hidden/Internal-DeferredShading"),
        ("builtin_hidden", "Hidden/Internal-DeferredReflections"),
        ("builtin_hidden", "Hidden/Internal-MotionVectors"),
        ("builtin_hidden", "Hidden/CubeBlend"),
        ("builtin_hidden", "Hidden/CubeBlur"),
        ("builtin_hidden", "Hidden/CubeCopy"),
        ("builtin_hidden", "Hidden/VideoDecode"),
        ("builtin_hidden", "Hidden/VideoComposite"),
        ("builtin_hidden", "Hidden/TerrainEngine/BillboardTree"),
        ("builtin_hidden", "Hidden/Internal-GUITexture"),
        ("builtin_hidden", "Hidden/Internal-GUITextureClip"),
        ("builtin_hidden", "Hidden/Internal-GUITextureClipText"),
        ("builtin_hidden", "Hidden/Internal-GUITextureBlit"),
        ("builtin_hidden", "Hidden/Internal-GUIRoundedRect"),
        ("builtin_hidden", "Hidden/Internal-GUIRoundedRectWithColorPerBorder"),
        ("builtin_hidden", "Hidden/Internal-UIE-ColorConversionBlit"),

        // Editor-only shaders (unity editor resources / preview / gizmos / selection)
        ("editor_only", "Hidden/Preview Color2D"),
        ("editor_only", "Hidden/Preview Alpha"),
        ("editor_only", "Hidden/Preview Transparent"),
        ("editor_only", "Hidden/Preview Encoded Normals"),
        ("editor_only", "Hidden/Editor Gizmo"),
        ("editor_only", "Hidden/Editor Gizmo Lit"),
        ("editor_only", "Hidden/OpaqueSelection"),
        ("editor_only", "Hidden/SceneViewSelectedOutline"),
        ("editor_only", "Hidden/Internal-GUIButton"),

        // Non-existent Hidden/ and non-Hidden/ names
        ("missing", "Hidden/DoesNotExist"),
        ("missing", "Hidden/Unbound/Masked/Hidden/Internal-UIRDefault"),
        ("missing", "Hidden/Preview Fake"),
        ("missing", "DoesNotExist"),
        ("missing", ""),

        // Non-shader built-in objects in unity_builtin_extra / unity default resources
        ("non_shader_builtin", "Cube"),
        ("non_shader_builtin", "Default-Material"),
        ("non_shader_builtin", "GameSkin"),
        ("non_shader_builtin", "LegacyRuntime"),
        ("non_shader_builtin", "UISprite"),
        ("non_shader_builtin", "Checkmark"),

        // Project-authored Hidden/ shader
        ("project", "Hidden/Probe/CustomHidden"),
    };

    readonly StringBuilder m_Out = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("ShaderFindProbe").AddComponent<ShaderFindProbe>();

    static string Esc(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"");

    void Rec(string key, bool found, string resolvedName)
    {
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":[\"")
            .Append(found ? "found" : "null").Append("\",\"")
            .Append(Esc(resolvedName)).Append("\"]}\n");
    }

    IEnumerator Start()
    {
        yield return null;
        int code = 0;
        try
        {
            foreach (var (group, name) in Cases)
            {
                var shader = Shader.Find(name);
                Rec($"{group}/{name}", shader != null, shader != null ? shader.name : "");
            }
            var custom = Shader.Find("Hidden/Probe/CustomHidden");
            m_Out.Append("{\"k\":\"project/custom_prop\",\"v\":")
                .Append(custom != null && custom.FindPropertyIndex("_ProbeTint") >= 0 ? "true" : "false")
                .Append("}\n");
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        }
        catch (Exception e) { Debug.LogError("shader find probe failed: " + e); code = 1; }
        var dir = Environment.GetEnvironmentVariable("SHADER_FIND_OUT");
        if (string.IsNullOrEmpty(dir)) Debug.Log(m_Out.ToString());
        else { Directory.CreateDirectory(dir); File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString()); }
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(code);
#else
        Application.Quit(code);
#endif
    }
}
