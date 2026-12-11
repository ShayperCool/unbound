using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Built-in RP directional cast shadows with <c>useCascadedShadowMaps: 0</c>
/// (<c>UNITY_NO_SCREENSPACE_SHADOWS</c>) plus compact uppercase <c>COLOR</c> property parity.
/// Captures PNGs and <c>events.txt</c> into <c>DIRECTSHADOWS_PROBE_OUT</c> and exits.
/// </summary>
public class DirectShadowsProbe : MonoBehaviour
{
    const int Width = 200, Height = 150;
    readonly List<GameObject> m_Case = new List<GameObject>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject("DirectShadowsProbe").AddComponent<DirectShadowsProbe>();

    GameObject Add(GameObject go)
    {
        m_Case.Add(go);
        return go;
    }

    (Renderer Ground, Renderer Caster) Stage(Material groundMat, Material casterMat)
    {
        var ground = Add(GameObject.CreatePrimitive(PrimitiveType.Plane));
        ground.transform.localScale = new Vector3(0.6f, 1f, 0.6f);
        var groundRenderer = ground.GetComponent<Renderer>();
        groundRenderer.sharedMaterial = groundMat;

        var cube = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        cube.transform.position = new Vector3(0f, 0.6f, 0.5f);
        cube.transform.rotation = Quaternion.Euler(0f, 25f, 0f);
        var casterRenderer = cube.GetComponent<Renderer>();
        casterRenderer.sharedMaterial = casterMat;

        return (groundRenderer, casterRenderer);
    }

    Light Directional(Vector3 euler, LightShadows shadows, float strength = 0.7f)
    {
        var go = Add(new GameObject("directional"));
        go.transform.rotation = Quaternion.Euler(euler);
        var l = go.AddComponent<Light>();
        l.type = LightType.Directional;
        l.color = Color.white;
        l.intensity = 1f;
        l.shadows = shadows;
        l.shadowStrength = strength;
        l.shadowBias = 0.05f;
        l.shadowNormalBias = 0.4f;
        return l;
    }

    void Capture(string dir, string name)
    {
        var go = Add(new GameObject("camera"));
        go.transform.position = new Vector3(0f, 2.6f, -4.2f);
        go.transform.LookAt(new Vector3(0f, 0.2f, 0.2f));
        var camera = go.AddComponent<Camera>();
        camera.fieldOfView = 45f;
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = 50f;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = new Color(0.08f, 0.1f, 0.14f);
        var target = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32);
        camera.targetTexture = target;
        camera.Render();
        RenderTexture.active = target;
        var texture = new Texture2D(Width, Height, TextureFormat.RGBA32, false);
        texture.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
        texture.Apply();
        RenderTexture.active = null;
        camera.targetTexture = null;
        File.WriteAllBytes(Path.Combine(dir, name + ".png"), texture.EncodeToPNG());
        DestroyImmediate(texture);
        DestroyImmediate(target);
        foreach (var o in m_Case) DestroyImmediate(o);
        m_Case.Clear();
    }

    static string FmtColor(Color c) =>
        string.Format(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###},{2:0.###},{3:0.###})", c.r, c.g, c.b, c.a);

    void Start()
    {
        string dir = Environment.GetEnvironmentVariable("DIRECTSHADOWS_PROBE_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);

        var errors = new List<string>();
        Application.LogCallback onLog = (msg, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception) errors.Add(msg);
        };
        Application.logMessageReceived += onLog;

        try
        {
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.ambientLight = new Color(0.15f, 0.15f, 0.18f);
            QualitySettings.shadows = ShadowQuality.All;
            QualitySettings.shadowCascades = 4;
            QualitySettings.shadowDistance = 40f;
            QualitySettings.shadowResolution = ShadowResolution.Medium;

            var mobileDiffuse = new Material(Shader.Find("Mobile/Diffuse"));
            var standard = new Material(Shader.Find("Standard")) { color = Color.white };
            var compactShader = Shader.Find("Probe/CompactColorDiffuse");
            var compactMat = new Material(compactShader) { name = "CompactMat" };
            Color initialColor = compactMat.color;
            compactMat.color = new Color(0.9f, 0.75f, 0.25f, 1f);
            Color updatedColor = compactMat.color;

            // 1. Direct soft shadow with Mobile/Diffuse + LightEvent observation.
            Stage(mobileDiffuse, mobileDiffuse);
            var sun = Directional(new Vector3(50f, -35f, 0f), LightShadows.Soft);
            int beforeShadowId = Shader.PropertyToID("_ProbeEvBeforeShadow");
            int afterShadowId = Shader.PropertyToID("_ProbeEvAfterShadow");
            int beforeMaskId = Shader.PropertyToID("_ProbeEvBeforeMask");
            int afterMaskId = Shader.PropertyToID("_ProbeEvAfterMask");
            Shader.SetGlobalFloat(beforeShadowId, 0f);
            Shader.SetGlobalFloat(afterShadowId, 0f);
            Shader.SetGlobalFloat(beforeMaskId, 0f);
            Shader.SetGlobalFloat(afterMaskId, 0f);
            var cbBs = new CommandBuffer(); cbBs.SetGlobalFloat(beforeShadowId, 1f);
            var cbAs = new CommandBuffer(); cbAs.SetGlobalFloat(afterShadowId, 1f);
            var cbBm = new CommandBuffer(); cbBm.SetGlobalFloat(beforeMaskId, 1f);
            var cbAm = new CommandBuffer(); cbAm.SetGlobalFloat(afterMaskId, 1f);
            sun.AddCommandBuffer(LightEvent.BeforeShadowMap, cbBs);
            sun.AddCommandBuffer(LightEvent.AfterShadowMap, cbAs);
            sun.AddCommandBuffer(LightEvent.BeforeScreenspaceMask, cbBm);
            sun.AddCommandBuffer(LightEvent.AfterScreenspaceMask, cbAm);
            Capture(dir, "direct_soft_mobile");
            cbBs.Dispose(); cbAs.Dispose(); cbBm.Dispose(); cbAm.Dispose();

            var sb = new StringBuilder();
            sb.Append("no_screenspace_define=").Append(GraphicsSettings.HasShaderDefine(BuiltinShaderDefine.UNITY_NO_SCREENSPACE_SHADOWS) ? "1" : "0").Append('\n');
            sb.Append("event_before_shadow=").Append(Shader.GetGlobalFloat(beforeShadowId) > 0.5f ? "1" : "0").Append('\n');
            sb.Append("event_after_shadow=").Append(Shader.GetGlobalFloat(afterShadowId) > 0.5f ? "1" : "0").Append('\n');
            sb.Append("event_before_mask=").Append(Shader.GetGlobalFloat(beforeMaskId) > 0.5f ? "1" : "0").Append('\n');
            sb.Append("event_after_mask=").Append(Shader.GetGlobalFloat(afterMaskId) > 0.5f ? "1" : "0").Append('\n');
            sb.Append("compact_has_color=").Append(compactMat.HasProperty("_Color") ? "1" : "0").Append('\n');
            sb.Append("compact_initial_color=").Append(FmtColor(initialColor)).Append('\n');
            sb.Append("compact_updated_color=").Append(FmtColor(updatedColor)).Append('\n');

            // 2. Direct hard shadow with Mobile/Diffuse.
            Stage(mobileDiffuse, mobileDiffuse);
            Directional(new Vector3(50f, -35f, 0f), LightShadows.Hard);
            Capture(dir, "direct_hard_mobile");

            // 3. Direct soft shadow with Standard shader.
            Stage(standard, standard);
            Directional(new Vector3(50f, -35f, 0f), LightShadows.Soft);
            Capture(dir, "direct_soft_standard");

            // 4. Direct soft shadow with custom compact COLOR surface shader.
            Stage(compactMat, compactMat);
            Directional(new Vector3(50f, -35f, 0f), LightShadows.Soft);
            Capture(dir, "direct_soft_custom_color");

            // 5. Control: LightShadows.None removes cast shadows.
            Stage(mobileDiffuse, mobileDiffuse);
            Directional(new Vector3(50f, -35f, 0f), LightShadows.None);
            Capture(dir, "control_no_shadows");

            // 6. Control: receiveShadows = false removes shadow on ground.
            var (groundNoRecv, _) = Stage(mobileDiffuse, mobileDiffuse);
            groundNoRecv.receiveShadows = false;
            Directional(new Vector3(50f, -35f, 0f), LightShadows.Soft);
            Capture(dir, "control_no_receive");

            // 7. Control: shadowCastingMode = Off removes cast shadow from cube.
            var (_, casterOff) = Stage(mobileDiffuse, mobileDiffuse);
            casterOff.shadowCastingMode = ShadowCastingMode.Off;
            Directional(new Vector3(50f, -35f, 0f), LightShadows.Soft);
            Capture(dir, "control_no_cast");

            sb.Append("error_count=").Append(errors.Count).Append('\n');
            File.WriteAllText(Path.Combine(dir, "events.txt"), sb.ToString());
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
