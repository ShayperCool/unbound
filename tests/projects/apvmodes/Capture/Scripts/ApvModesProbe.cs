#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;

/// <summary>
/// Measures Adaptive Probe Volume modes (L1 vs L2, PerPixel vs PerVertex vs Mixed SH,
/// sky occlusion &amp; shading direction, rendering layers, lighting scenarios &amp; blending,
/// GPU &amp; disk streaming) in Play mode. Writes values.jsonl and PNG captures into
/// APV_MODES_OUT, then exits Play mode.
/// </summary>
public sealed class ApvModesProbe : MonoBehaviour
{
    const int k_ForwardPlusRenderer = 1;
    const int k_Size = 96;

    // Scene object layers (camera culling masks; independent of renderingLayerMask).
    const int k_GridLayer = 8;
    const int k_NormalMapLayer = 9;
    const int k_LayersMatchLayer = 10;
    const int k_LayersSwapLayer = 11;
    const int k_LayersUnmappedLayer = 12;

    // Volume layers for ProbeVolumesOptions overrides.
    const int k_SkyOnVolumeLayer = 13;
    const int k_SkyOffVolumeLayer = 14;

    // Rendering layer masks matching the baked ProbeVolumeBakingSet.
    const uint k_RenderLayerA = 1u << 0;
    const uint k_RenderLayerB = 1u << 1;
    const uint k_RenderLayerUnmapped = 1u << 2;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<(string key, Camera camera)> m_Stages = new List<(string, Camera)>();
    Camera m_GridSkyOnCam;
    Camera m_ForwardPlusCam;
    Texture2D m_Shot;
    int m_Frame;
    bool m_Done;
    bool m_SupportScenarios;
    bool m_SupportBlending;
    bool m_SupportStreaming;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        Time.captureFramerate = 30;
        new GameObject("ApvModesProbe").AddComponent<ApvModesProbe>();
    }

    static string Escape(string s)
    {
        var b = new StringBuilder();
        foreach (char c in s)
        {
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c == '\n') b.Append("\\n");
            else if (c < ' ') b.Append("\\u").Append(((int)c).ToString("x4"));
            else b.Append(c);
        }
        return b.ToString();
    }

    void Rec(string key, string value) => m_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"").Append(Escape(value ?? "<null>")).Append("\"}\n");

    static Material LitMat(Color color, Texture2D bumpMap = null)
    {
        var shader = Shader.Find("Universal Render Pipeline/Lit");
        if (shader == null) throw new InvalidOperationException("no URP Lit shader");
        var mat = new Material(shader);
        mat.SetColor("_BaseColor", color);
        mat.SetFloat("_Smoothness", 0f);
        if (bumpMap != null)
        {
            mat.EnableKeyword("_NORMALMAP");
            mat.SetTexture("_BumpMap", bumpMap);
            mat.SetFloat("_BumpScale", 1.5f);
        }
        return mat;
    }

    /// <summary>Deterministic procedural normal map (wavy facets) so PerPixel vs PerVertex/Mixed SH
    /// evaluation produces a clear visual difference.</summary>
    static Texture2D CreateBumpTexture()
    {
        const int sz = 64;
        var tex = new Texture2D(sz, sz, TextureFormat.RGBA32, false, true);
        var pixels = new Color[sz * sz];
        for (int y = 0; y < sz; y++)
        {
            for (int x = 0; x < sz; x++)
            {
                float u = (x + 0.5f) / sz * Mathf.PI * 6f;
                float v = (y + 0.5f) / sz * Mathf.PI * 6f;
                Vector3 n = new Vector3(Mathf.Sin(u) * 0.7f, Mathf.Cos(v) * 0.7f, 1.0f).normalized;
                // Standard tangent-space normal packing (uncompressed RGBA: R=nx, G=ny, B=nz, A=nx).
                pixels[y * sz + x] = new Color(n.x * 0.5f + 0.5f, n.y * 0.5f + 0.5f, n.z * 0.5f + 0.5f, n.x * 0.5f + 0.5f);
            }
        }
        tex.SetPixels(pixels);
        tex.Apply(false, false);
        return tex;
    }

    static GameObject Sphere(string name, Vector3 position, float scale, Material material, int layer, uint renderingLayerMask, LightProbeUsage probeUsage = LightProbeUsage.BlendProbes)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        go.name = name;
        Destroy(go.GetComponent<Collider>());
        go.layer = layer;
        go.transform.position = position;
        go.transform.localScale = Vector3.one * scale;
        var mr = go.GetComponent<MeshRenderer>();
        mr.sharedMaterial = material;
        mr.renderingLayerMask = renderingLayerMask;
        mr.lightProbeUsage = probeUsage;
        return go;
    }

    static GameObject CoarseQuad(string name, Vector3 position, Vector3 scale, Material material, int layer, uint renderingLayerMask)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Quad);
        go.name = name;
        Destroy(go.GetComponent<Collider>());
        go.layer = layer;
        go.transform.position = position;
        go.transform.localScale = scale;
        var mr = go.GetComponent<MeshRenderer>();
        mr.sharedMaterial = material;
        mr.renderingLayerMask = renderingLayerMask;
        return go;
    }

    Camera Stage(string key, Vector3 position, Vector3 target, float fov, int volumeLayer, params int[] layers)
    {
        var camera = new GameObject("camera " + key).AddComponent<Camera>();
        camera.transform.position = position;
        camera.transform.rotation = Quaternion.LookRotation(target - position);
        camera.fieldOfView = fov;
        camera.nearClipPlane = 0.1f;
        camera.farClipPlane = 50f;
        camera.clearFlags = CameraClearFlags.Skybox;
        int mask = 1 << 0;
        foreach (int layer in layers) mask |= 1 << layer;
        camera.cullingMask = mask;
        camera.targetTexture = new RenderTexture(k_Size, k_Size, 24);
        var data = camera.GetUniversalAdditionalCameraData();
        data.renderPostProcessing = false;
        data.antialiasing = AntialiasingMode.None;
        data.volumeLayerMask = 1 << volumeLayer;
        m_Stages.Add((key, camera));
        return camera;
    }

    static ProbeVolumesOptions VolumeOptions(string name, int layer)
    {
        var volume = new GameObject(name) { layer = layer }.AddComponent<Volume>();
        volume.isGlobal = true;
        volume.priority = 10f;
        var profile = ScriptableObject.CreateInstance<VolumeProfile>();
        var options = profile.Add<ProbeVolumesOptions>(true);
        volume.sharedProfile = profile;
        return options;
    }

    static SphericalHarmonicsL2 MakeDirectionalAmbient(Color skyColor, Color horizonColor, Color groundColor, Vector3 keyDir, Color keyColor)
    {
        var sh = new SphericalHarmonicsL2();
        sh.AddAmbientLight(horizonColor);
        sh.AddDirectionalLight(Vector3.up, skyColor, 1.0f);
        sh.AddDirectionalLight(Vector3.down, groundColor, 1.0f);
        sh.AddDirectionalLight(keyDir.normalized, keyColor, 1.2f);
        return sh;
    }

    void Start()
    {
        try
        {
            if (Camera.main != null) Camera.main.enabled = false;
            m_Shot = new Texture2D(k_Size, k_Size, TextureFormat.RGBA32, false);

            var asset = UniversalRenderPipeline.asset;
            m_SupportScenarios = asset != null && asset.supportProbeVolumeScenarios;
            m_SupportBlending = asset != null && asset.supportProbeVolumeScenarioBlending;
            m_SupportStreaming = asset != null && asset.supportProbeVolumeGPUStreaming && asset.supportProbeVolumeDiskStreaming;
            if (asset != null && asset.supportProbeVolumeGPUStreaming)
                ProbeReferenceVolume.instance.loadMaxCellsPerFrame = true;

            // Strong directional ambient probe for sky occlusion & shading-direction controls.
            RenderSettings.ambientMode = AmbientMode.Custom;
            RenderSettings.ambientProbe = MakeDirectionalAmbient(
                new Color(0.15f, 0.75f, 1.0f),
                new Color(0.25f, 0.15f, 0.08f),
                new Color(0.05f, 0.1f, 0.05f),
                new Vector3(0.4f, 0.8f, -0.45f),
                new Color(0.9f, 0.85f, 0.3f));

            var skyOn = VolumeOptions("sky on volume", k_SkyOnVolumeLayer);
            skyOn.skyOcclusionIntensityMultiplier.Override(1.0f);
            skyOn.samplingNoise.Override(0f);

            var skyOff = VolumeOptions("sky off volume", k_SkyOffVolumeLayer);
            skyOff.skyOcclusionIntensityMultiplier.Override(0.0f);
            skyOff.samplingNoise.Override(0f);

            var lit = LitMat(new Color(0.55f, 0.55f, 0.55f, 1f));
            var bumpLit = LitMat(new Color(0.55f, 0.55f, 0.55f, 1f), CreateBumpTexture());

            // 1. Grid of matte spheres across both chambers (left under roof = layerA, right open sky = layerB).
            int idx = 0;
            foreach (float y in new[] { 0.6f, 1.6f, 2.5f })
            {
                foreach (float x in new[] { -3.0f, -1.5f, 1.5f, 3.0f })
                {
                    uint rMask = x < 0f ? k_RenderLayerA : k_RenderLayerB;
                    Sphere("grid " + idx++, new Vector3(x, y, 0.2f), 0.75f, lit, k_GridLayer, rMask);
                }
            }

            // 2. Normal-mapped spheres + coarse 2-triangle quad + LightProbeUsage.Off sphere for SH eval mode controls.
            Sphere("bump left", new Vector3(-2.0f, 1.95f, -0.3f), 1.1f, bumpLit, k_NormalMapLayer, k_RenderLayerA);
            Sphere("bump right", new Vector3(2.0f, 1.95f, -0.3f), 1.1f, bumpLit, k_NormalMapLayer, k_RenderLayerB);
            Sphere("bump ambient off", new Vector3(-1.9f, 0.75f, -2.4f), 0.95f, bumpLit, k_NormalMapLayer, k_RenderLayerA, LightProbeUsage.Off);
            CoarseQuad("coarse quad", new Vector3(1.9f, 0.75f, -2.2f), new Vector3(2.6f, 1.05f, 1f), lit, k_NormalMapLayer, k_RenderLayerB);

            // 3. Rendering-layer spheres placed inside the mixed-layer probe cell x in [-1, 0], y in [1, 2], z in [0, 1]
            // where the x = -1 corners carry RoomA (bit 0) and the x = 0 corners carry RoomB (bit 1).
            var layerPositions = new[]
            {
                new Vector3(-0.55f, 1.05f, 0.25f),
                new Vector3(-0.55f, 1.85f, 0.25f),
                new Vector3(-0.55f, 1.45f, 1.10f),
            };
            for (int i = 0; i < layerPositions.Length; i++)
            {
                var p = layerPositions[i];
                // Matching layer: samples RoomA probes (warm red chamber).
                Sphere("match " + i, p, 0.68f, lit, k_LayersMatchLayer, k_RenderLayerA);
                // Swapped layer: samples RoomB probes (cool blue/bright chamber).
                Sphere("swap " + i, p, 0.68f, lit, k_LayersSwapLayer, k_RenderLayerB);
                // Unmapped layer (bit 2, outside baked masks -> shader enables all layers 0xFFFFFFFF).
                Sphere("unmap " + i, p, 0.68f, lit, k_LayersUnmappedLayer, k_RenderLayerUnmapped);
            }

            var eye = new Vector3(0f, 1.5f, -7.2f);
            var at = new Vector3(0f, 1.5f, 0f);
            m_GridSkyOnCam = Stage("grid-sky-on", eye, at, 55f, k_SkyOnVolumeLayer, k_GridLayer);
            Stage("grid-sky-off", eye, at, 55f, k_SkyOffVolumeLayer, k_GridLayer);
            Stage("sh-eval", new Vector3(0f, 1.5f, -6.4f), new Vector3(0f, 1.35f, -0.5f), 58f, k_SkyOnVolumeLayer, k_NormalMapLayer);

            // Camera inside RoomA looking at the mixed-layer spheres beside the divider wall.
            var divEye = new Vector3(-2.35f, 1.45f, -1.55f);
            var divAt = new Vector3(-0.55f, 1.45f, 0.55f);
            Stage("layers-match", divEye, divAt, 48f, k_SkyOffVolumeLayer, k_LayersMatchLayer);
            Stage("layers-swapped", divEye, divAt, 48f, k_SkyOffVolumeLayer, k_LayersSwapLayer);
            Stage("layers-unmapped", divEye, divAt, 48f, k_SkyOffVolumeLayer, k_LayersUnmappedLayer);

            m_ForwardPlusCam = Stage("forward-plus", eye, at, 55f, k_SkyOnVolumeLayer, k_GridLayer);
            m_ForwardPlusCam.GetUniversalAdditionalCameraData().SetRenderer(k_ForwardPlusRenderer);

            // Under GPU+disk streaming with maxSHChunkCount == 1, Core RP 17.0.4 allocates one
            // double-buffered CellStreamingScratchBuffer. Keeping one camera active during
            // streaming frames prevents 7 cameras in one frame from wrapping the 2-slot buffer
            // before Metal finishes earlier UploadData dispatches.
            if (m_SupportStreaming)
                SetSecondaryCamerasEnabled(false);
        }
        catch (Exception e)
        {
            Debug.LogError("apvmodes probe: setup failed: " + e);
            m_Done = true;
            EditorApplication.ExitPlaymode();
            EditorApplication.Exit(1);
        }
    }

    void CaptureCamera(string name, Camera camera)
    {
        var dir = Environment.GetEnvironmentVariable("APV_MODES_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        var active = RenderTexture.active;
        RenderTexture.active = camera.targetTexture;
        m_Shot.ReadPixels(new Rect(0f, 0f, k_Size, k_Size), 0, 0);
        m_Shot.Apply();
        File.WriteAllBytes(Path.Combine(dir, name + ".png"), m_Shot.EncodeToPNG());
        RenderTexture.active = active;
    }

    void RecordState(string prefix)
    {
        var volume = ProbeReferenceVolume.instance;
        var asset = UniversalRenderPipeline.asset;
        Rec(prefix + " initialized", volume.isInitialized.ToString());
        Rec(prefix + " data loaded", volume.DataHasBeenLoaded().ToString());
        Rec(prefix + " sh bands", volume.shBands.ToString());
        Rec(prefix + " sky occlusion", volume.skyOcclusion.ToString());
        Rec(prefix + " sky shading direction", volume.skyOcclusionShadingDirection.ToString());
        Rec(prefix + " video memory", volume.GetVideoMemoryCost().ToString());
        Rec(prefix + " lighting scenario", volume.lightingScenario ?? "<null>");
        Rec(prefix + " other scenario", volume.otherScenario ?? "<null>");
        Rec(prefix + " blending factor", volume.scenarioBlendingFactor.ToString("F2", System.Globalization.CultureInfo.InvariantCulture));
        Rec(prefix + " sh eval mode", asset != null ? asset.shEvalMode.ToString() : "<null>");
        Rec(prefix + " gpu streaming", asset != null ? asset.supportProbeVolumeGPUStreaming.ToString() : "<null>");
        Rec(prefix + " disk streaming", asset != null ? asset.supportProbeVolumeDiskStreaming.ToString() : "<null>");
        Rec(prefix + " kw l1", Shader.IsKeywordEnabled("PROBE_VOLUMES_L1").ToString());
        Rec(prefix + " kw l2", Shader.IsKeywordEnabled("PROBE_VOLUMES_L2").ToString());
        Rec(prefix + " kw eval vertex", Shader.IsKeywordEnabled("EVALUATE_SH_VERTEX").ToString());
        Rec(prefix + " kw eval mixed", Shader.IsKeywordEnabled("EVALUATE_SH_MIXED").ToString());
        Rec(prefix + " kw light layers", Shader.IsKeywordEnabled("_LIGHT_LAYERS").ToString());
    }

    void Finish()
    {
        m_Done = true;
        m_Out.Append("{\"k\": \"complete\", \"v\": true}\n");
        var dir = Environment.GetEnvironmentVariable("APV_MODES_OUT");
        if (!string.IsNullOrEmpty(dir)) File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
        EditorApplication.ExitPlaymode();
        EditorApplication.Exit(0);
    }

    void SetSecondaryCamerasEnabled(bool enabled)
    {
        foreach (var (_, camera) in m_Stages)
        {
            if (camera != m_GridSkyOnCam)
                camera.enabled = enabled;
        }
    }

    void Update()
    {
        if (m_Done) return;
        m_Frame++;

        int initialFrame = m_SupportStreaming ? 26 : 14;
        int dynamicFrame = initialFrame + 4;
        int coolFrame = m_SupportStreaming ? dynamicFrame + 24 : 32;

        if (m_SupportStreaming && (m_Frame == initialFrame - 4 || m_Frame == coolFrame - 4))
            SetSecondaryCamerasEnabled(true);

        if (m_Frame == initialFrame)
        {
            RecordState("initial");
            foreach (var (key, camera) in m_Stages)
                CaptureCamera(key, camera);
            if (m_SupportStreaming)
                SetSecondaryCamerasEnabled(false);

            // Change ambient probe dynamically for sky occlusion runtime modulation control.
            RenderSettings.ambientProbe = MakeDirectionalAmbient(
                new Color(0.1f, 1.0f, 0.25f),
                new Color(0.85f, 0.1f, 0.75f),
                new Color(0.05f, 0.05f, 0.2f),
                new Vector3(-0.6f, 0.6f, -0.5f),
                new Color(1.0f, 0.2f, 0.85f));
            return;
        }

        if (m_Frame == dynamicFrame)
        {
            CaptureCamera("grid-sky-dynamic", m_GridSkyOnCam);
            if (!m_SupportScenarios)
            {
                Finish();
                return;
            }
            ProbeReferenceVolume.instance.lightingScenario = "Cool";
            return;
        }

        if (m_SupportScenarios && m_Frame == coolFrame)
        {
            Rec("cool lighting scenario", ProbeReferenceVolume.instance.lightingScenario ?? "<null>");
            Rec("cool blending factor", ProbeReferenceVolume.instance.scenarioBlendingFactor.ToString("F2", System.Globalization.CultureInfo.InvariantCulture));
            CaptureCamera("scenario-cool", m_GridSkyOnCam);
            CaptureCamera("scenario-cool-fp", m_ForwardPlusCam);
            if (!m_SupportBlending)
            {
                Finish();
                return;
            }
            ProbeReferenceVolume.instance.BlendLightingScenario("Default", 0.5f);
            return;
        }

        if (m_SupportScenarios && m_SupportBlending && m_Frame == coolFrame + 14)
        {
            Rec("blend05 lighting scenario", ProbeReferenceVolume.instance.lightingScenario ?? "<null>");
            Rec("blend05 other scenario", ProbeReferenceVolume.instance.otherScenario ?? "<null>");
            Rec("blend05 blending factor", ProbeReferenceVolume.instance.scenarioBlendingFactor.ToString("F2", System.Globalization.CultureInfo.InvariantCulture));
            CaptureCamera("scenario-blend-05", m_GridSkyOnCam);
            ProbeReferenceVolume.instance.scenarioBlendingFactor = 0.8f;
            return;
        }

        if (m_SupportScenarios && m_SupportBlending && m_Frame == coolFrame + 22)
        {
            Rec("blend08 lighting scenario", ProbeReferenceVolume.instance.lightingScenario ?? "<null>");
            Rec("blend08 other scenario", ProbeReferenceVolume.instance.otherScenario ?? "<null>");
            Rec("blend08 blending factor", ProbeReferenceVolume.instance.scenarioBlendingFactor.ToString("F2", System.Globalization.CultureInfo.InvariantCulture));
            CaptureCamera("scenario-blend-08", m_GridSkyOnCam);
            Finish();
        }
    }
}
#endif
