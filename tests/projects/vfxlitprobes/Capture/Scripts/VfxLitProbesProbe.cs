#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;
using UnityEngine.VFX;

/// <summary>
/// Records VFX Graph lit outputs illuminated by baked Light Probes (LightProbes.unity) and
/// baked Adaptive Probe Volumes (ProbeVolumes.unity), with value readbacks, pixel-luminance
/// controls, and PNG captures into VFX_LIT_PROBES_OUT.
/// </summary>
public sealed class VfxLitProbesProbe : MonoBehaviour
{
    const int k_ForwardRenderer = 0;
    const int k_ForwardPlusRenderer = 1;
    const int k_DeferredRenderer = 2;
    const int k_Size = 64;

    // Layers so each camera sees only its own VFX emitter(s) against a clean black/room background.
    const int k_LayerQuadMove = 8;
    const int k_LayerQuadOff = 9;
    const int k_LayerQuadAnchor = 10;
    const int k_LayerQuadCustom = 11;
    const int k_LayerQuadLppv = 12;
    const int k_LayerQuadOutside = 13;
    const int k_LayerMeshMove = 14;
    const int k_LayerMeshOff = 15;
    const int k_LayerStrip = 16;
    const int k_LayerGraph = 17;
    const int k_LayerGraphOff = 18;
    const int k_LayerAlpha = 19;
    const int k_LayerLayers = 20;
    const int k_LayerQuadLpOff = 21;

    // Volume layers for ProbeVolumesOptions controls.
    const int k_VolLayerApvZero = 24;
    const int k_VolLayerApvOffset = 25;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<Stage> m_Stages = new List<Stage>();
    Texture2D m_Shot;
    int m_Frame;
    bool m_Done;
    bool m_IsApv;

    // LightProbes mode dynamic handles
    VisualEffect m_QuadMoveVfx;
    VisualEffect m_MeshMoveVfx;
    Camera m_QuadMoveCam;
    Camera m_MeshMoveCam;
    VisualEffect m_QuadOutsideVfx;

    // APV mode rendering-layer handles
    VFXRenderer m_LayerLeftR;
    VFXRenderer m_LayerRightR;
    Camera m_LayerCam;

    sealed class Stage
    {
        public string Key;
        public Camera Camera;
        public int[] Frames;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        Time.captureFramerate = 30;
        new GameObject("VfxLitProbesProbe").AddComponent<VfxLitProbesProbe>();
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

    static string F(float v) => v.ToString("0.000", CultureInfo.InvariantCulture);

    static VisualEffectAsset LoadGraph(string name)
    {
        var path = "Assets/Graphs/" + name + ".vfx";
        var asset = AssetDatabase.LoadAssetAtPath<VisualEffectAsset>(path);
        if (asset == null) throw new InvalidOperationException("missing VFX asset: " + path);
        return asset;
    }

    static VisualEffect SpawnVfx(string name, string graphName, Vector3 pos, int layer, LightProbeUsage probeUsage, uint seed = 1234u)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = pos;
        var vfx = go.AddComponent<VisualEffect>();
        vfx.resetSeedOnPlay = false;
        vfx.startSeed = seed;
        vfx.visualEffectAsset = LoadGraph(graphName);
        var renderer = go.GetComponent<VFXRenderer>();
        renderer.lightProbeUsage = probeUsage;
        return vfx;
    }

    Camera AddStage(string key, Vector3 pos, Vector3 target, float fov, int layerMask, int[] frames,
        int rendererIndex = k_ForwardRenderer, bool includeDefaultRoom = false, int volumeLayerMask = 1)
    {
        var camera = new GameObject("cam " + key).AddComponent<Camera>();
        camera.transform.position = pos;
        camera.transform.rotation = Quaternion.LookRotation(target - pos);
        camera.fieldOfView = fov;
        camera.nearClipPlane = 0.1f;
        camera.farClipPlane = 50f;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = Color.black;
        camera.cullingMask = layerMask | (includeDefaultRoom ? (1 << 0) : 0);
        camera.targetTexture = new RenderTexture(k_Size, k_Size, 24);
        var data = camera.GetUniversalAdditionalCameraData();
        data.SetRenderer(rendererIndex);
        data.renderPostProcessing = false;
        data.antialiasing = AntialiasingMode.None;
        data.volumeLayerMask = volumeLayerMask;
        m_Stages.Add(new Stage { Key = key, Camera = camera, Frames = frames });
        return camera;
    }

    static ProbeVolumesOptions AddApvVolume(string name, int layer)
    {
        var vol = new GameObject(name) { layer = layer }.AddComponent<Volume>();
        vol.isGlobal = true;
        vol.priority = 10f;
        var profile = ScriptableObject.CreateInstance<VolumeProfile>();
        var opts = profile.Add<ProbeVolumesOptions>(true);
        vol.sharedProfile = profile;
        return opts;
    }

    void Start()
    {
        try
        {
            if (Camera.main != null) Camera.main.enabled = false;
            m_Shot = new Texture2D(k_Size, k_Size, TextureFormat.RGBA32, false);
            m_IsApv = SceneManager.GetActiveScene().name == "ProbeVolumes";
            Rec("scene", SceneManager.GetActiveScene().name);

            // Check default VFXRenderer probe properties on a freshly added VisualEffect.
            var probeDefaultGo = new GameObject("DefaultCheck");
            probeDefaultGo.AddComponent<VisualEffect>();
            var defR = probeDefaultGo.GetComponent<VFXRenderer>();
            Rec("default lightProbeUsage", defR.lightProbeUsage.ToString());
            Rec("default reflectionProbeUsage", defR.reflectionProbeUsage.ToString());
            Rec("default probeAnchor", defR.probeAnchor == null ? "null" : defR.probeAnchor.name);
            Destroy(probeDefaultGo);

            if (m_IsApv)
                SetupApv();
            else
                SetupLightProbes();
        }
        catch (Exception e)
        {
            Debug.LogError("vfxlitprobes setup failed: " + e);
            m_Done = true;
            EditorApplication.ExitPlaymode();
            EditorApplication.Exit(1);
        }
    }

    void SetupLightProbes()
    {
        var lp = LightmapSettings.lightProbes;
        Rec("lightprobes present", (lp != null).ToString());
        Rec("lightprobes count", lp != null ? lp.count.ToString() : "0");

        // Record interpolated probe DC terms at left, center, right for sanity verification.
        foreach (var (tag, p) in new[] { ("left", new Vector3(-2.5f, 1.5f, 0f)), ("center", new Vector3(0f, 1.5f, 0f)), ("right", new Vector3(2.5f, 1.5f, 0f)) })
        {
            LightProbes.GetInterpolatedProbe(p, null, out var sh);
            Rec("probe dc " + tag, $"{F(sh[0, 0])},{F(sh[1, 0])},{F(sh[2, 0])}");
        }

        // 1. Moving LitQuadCompact (BlendProbes): frame 5 left (red), frame 10 center, frame 15 right (blue), frame 20 no-probes ambient fallback.
        m_QuadMoveVfx = SpawnVfx("QuadMove", "LitQuadCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerQuadMove, LightProbeUsage.BlendProbes);
        m_QuadMoveCam = AddStage("lp-quad-move", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadMove, new[] { 5, 10, 15, 20 });

        // 2. Control: LightProbeUsage.Off at red left position (should show dark flat ambient, NOT red!).
        SpawnVfx("QuadOff", "LitQuadCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerQuadOff, LightProbeUsage.Off);
        AddStage("lp-quad-off", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadOff, new[] { 5, 20 });

        // 3. Control: probeAnchor override — emitter sits at red left, anchor at blue right -> turns blue!
        var anchor = new GameObject("BlueAnchor");
        anchor.transform.position = new Vector3(2.5f, 1.5f, 0f);
        var quadAnchor = SpawnVfx("QuadAnchor", "LitQuadCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerQuadAnchor, LightProbeUsage.BlendProbes);
        quadAnchor.GetComponent<VFXRenderer>().probeAnchor = anchor.transform;
        AddStage("lp-quad-anchor", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadAnchor, new[] { 5 });

        // 4. Control: LightProbeUsage.CustomProvided — vivid green SH via MaterialPropertyBlock.
        var quadCustom = SpawnVfx("QuadCustom", "LitQuadCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerQuadCustom, LightProbeUsage.CustomProvided);
        var customSh = new SphericalHarmonicsL2();
        customSh.AddAmbientLight(new Color(0.05f, 0.95f, 0.1f, 1f));
        var mpb = new MaterialPropertyBlock();
        mpb.CopySHCoefficientArraysFrom(new[] { customSh });
        quadCustom.GetComponent<VFXRenderer>().SetPropertyBlock(mpb);
        AddStage("lp-quad-custom", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadCustom, new[] { 5 });

        // 5. Control: LightProbeUsage.UseProxyVolume in URP 17 (with LPPV component attached).
        var quadLppv = SpawnVfx("QuadLppv", "LitQuadCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerQuadLppv, LightProbeUsage.UseProxyVolume);
        var lppv = quadLppv.gameObject.AddComponent<LightProbeProxyVolume>();
        lppv.boundingBoxMode = LightProbeProxyVolume.BoundingBoxMode.Custom;
        lppv.sizeCustom = new Vector3(2f, 2f, 2f);
        AddStage("lp-quad-lppv", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadLppv, new[] { 5 });

        // 6. Outside probe hull (x = -6.0): BlendProbes — frame 5 under kLightProbeUseAmbientProbe,
        // frame 10 under kLightProbeSearchTetrahedralHull (control verifying strategy switches output).
        m_QuadOutsideVfx = SpawnVfx("QuadOutside", "LitQuadCompact", new Vector3(-6.0f, 1.5f, 0f), k_LayerQuadOutside, LightProbeUsage.BlendProbes);
        AddStage("lp-quad-outside", new Vector3(-6.0f, 1.5f, -2.5f), new Vector3(-6.0f, 1.5f, 0f), 45f, 1 << k_LayerQuadOutside, new[] { 5, 10 });

        // 7. LitMeshCompact (Output Particle URP Lit Mesh): BlendProbes moving left->right, plus Off control.
        m_MeshMoveVfx = SpawnVfx("MeshMove", "LitMeshCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerMeshMove, LightProbeUsage.BlendProbes);
        m_MeshMoveCam = AddStage("lp-mesh-move", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerMeshMove, new[] { 5, 15 });
        SpawnVfx("MeshOff", "LitMeshCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerMeshOff, LightProbeUsage.Off);
        AddStage("lp-mesh-off", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerMeshOff, new[] { 5 });

        // 8. Deferred renderer with BlendProbes (LitQuadCompact + LitMeshCompact at left).
        AddStage("lp-quad-deferred", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerQuadMove, new[] { 5 }, k_DeferredRenderer);

        // 9. LitStripWide with BlendProbes at left.
        SpawnVfx("StripLp", "LitStripWide", new Vector3(-2.5f, 0f, 0f), k_LayerStrip, LightProbeUsage.BlendProbes);
        AddStage("lp-strip", new Vector3(-2.5f, 1.5f, -4.5f), new Vector3(-2.5f, 1.5f, 0f), 55f, 1 << k_LayerStrip, new[] { 5 });

        // 10. LitGraphCompact (URP Lit Shader Graph VFX): BlendProbes vs Off at left.
        SpawnVfx("GraphLp", "LitGraphCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerGraph, LightProbeUsage.BlendProbes);
        AddStage("lp-graph-blend", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerGraph, new[] { 5 });
        SpawnVfx("GraphLpOff", "LitGraphCompact", new Vector3(-2.5f, 1.5f, 0f), k_LayerGraphOff, LightProbeUsage.Off);
        AddStage("lp-graph-off", new Vector3(-2.5f, 1.5f, -2.5f), new Vector3(-2.5f, 1.5f, 0f), 45f, 1 << k_LayerGraphOff, new[] { 5 });

        // 11. Sorted Alpha-blended LitQuadAlpha with BlendProbes at left (bounds center shifted left via transform).
        SpawnVfx("AlphaLp", "LitQuadAlpha", new Vector3(-2.5f, 0f, 0f), k_LayerAlpha, LightProbeUsage.BlendProbes);
        AddStage("lp-alpha", new Vector3(-2.5f, 1.5f, -4.5f), new Vector3(-2.5f, 1.5f, 0f), 55f, 1 << k_LayerAlpha, new[] { 5 });
    }

    void SetupApv()
    {
        var eye = new Vector3(0f, 1.5f, -6.5f);
        var at = new Vector3(0f, 1.5f, 0f);

        // 1. LitQuadWide spanning both chambers (red left, blue/green right) with BlendProbes.
        SpawnVfx("ApvQuad", "LitQuadWide", Vector3.zero, k_LayerQuadMove, LightProbeUsage.BlendProbes);
        AddStage("apv-quad-forward", eye, at, 52f, 1 << k_LayerQuadMove, new[] { 5 }, k_ForwardRenderer);
        AddStage("apv-quad-fplus", eye, at, 52f, 1 << k_LayerQuadMove, new[] { 5 }, k_ForwardPlusRenderer);
        AddStage("apv-quad-deferred", eye, at, 52f, 1 << k_LayerQuadMove, new[] { 5 }, k_DeferredRenderer);

        // 2. Control: APV intensityMultiplier = 0 (proves APV modulates the lit VFX pixels!).
        var zeroOpts = AddApvVolume("ApvZeroVolume", k_VolLayerApvZero);
        zeroOpts.intensityMultiplier.Override(0f);
        AddStage("apv-quad-zero-ctrl", eye, at, 52f, 1 << k_LayerQuadMove, new[] { 5 }, k_ForwardRenderer, volumeLayerMask: 1 << k_VolLayerApvZero);

        // 3. Control: APV ProbeVolumesOptions worldOffset + intensityMultiplier = 0.5.
        var offsetOpts = AddApvVolume("ApvOffsetVolume", k_VolLayerApvOffset);
        offsetOpts.worldOffset.Override(new Vector3(1.5f, 0f, 0f));
        offsetOpts.intensityMultiplier.Override(0.6f);
        AddStage("apv-quad-options", eye, at, 52f, 1 << k_LayerQuadMove, new[] { 5 }, k_ForwardRenderer, volumeLayerMask: 1 << k_VolLayerApvOffset);

        // 4. Control: VFXRenderer.lightProbeUsage = Off under APV.
        SpawnVfx("ApvQuadLpOff", "LitQuadWide", Vector3.zero, k_LayerQuadLpOff, LightProbeUsage.Off);
        AddStage("apv-quad-lp-off", eye, at, 52f, 1 << k_LayerQuadLpOff, new[] { 5 }, k_ForwardRenderer);

        // 5. LitMeshWide spanning both chambers (Forward & Deferred).
        SpawnVfx("ApvMesh", "LitMeshWide", Vector3.zero, k_LayerMeshMove, LightProbeUsage.BlendProbes);
        AddStage("apv-mesh-forward", eye, at, 52f, 1 << k_LayerMeshMove, new[] { 5 }, k_ForwardRenderer);
        AddStage("apv-mesh-deferred", eye, at, 52f, 1 << k_LayerMeshMove, new[] { 5 }, k_DeferredRenderer);

        // 6. LitStripWide spanning both chambers.
        SpawnVfx("ApvStrip", "LitStripWide", Vector3.zero, k_LayerStrip, LightProbeUsage.BlendProbes);
        AddStage("apv-strip-forward", eye, at, 52f, 1 << k_LayerStrip, new[] { 5 }, k_ForwardRenderer);

        // 7. LitGraphWide (URP Lit Shader Graph VFX) spanning both chambers.
        SpawnVfx("ApvGraph", "LitGraphWide", Vector3.zero, k_LayerGraph, LightProbeUsage.BlendProbes);
        AddStage("apv-graph-forward", eye, at, 52f, 1 << k_LayerGraph, new[] { 5 }, k_ForwardRenderer);

        // 8. Sorted Alpha-blended LitQuadAlpha spanning both chambers.
        SpawnVfx("ApvAlpha", "LitQuadAlpha", Vector3.zero, k_LayerAlpha, LightProbeUsage.BlendProbes);
        AddStage("apv-alpha-forward", eye, at, 52f, 1 << k_LayerAlpha, new[] { 5 }, k_ForwardRenderer);

        // 9. Rendering layers: two compact emitters flanking the thin divider (x=-0.55 RoomA, x=+0.55 RoomB).
        // Frame 5: matched masks (RoomA / RoomB); Frame 10: swapped masks (RoomB / RoomA).
        var left = SpawnVfx("ApvLayerLeft", "LitQuadCompact", new Vector3(-0.55f, 1.5f, 0f), k_LayerLayers, LightProbeUsage.BlendProbes);
        var right = SpawnVfx("ApvLayerRight", "LitQuadCompact", new Vector3(0.55f, 1.5f, 0f), k_LayerLayers, LightProbeUsage.BlendProbes);
        m_LayerLeftR = left.GetComponent<VFXRenderer>();
        m_LayerRightR = right.GetComponent<VFXRenderer>();
        m_LayerLeftR.renderingLayerMask = 1u << 0;
        m_LayerRightR.renderingLayerMask = 1u << 1;
        m_LayerCam = AddStage("apv-layers", new Vector3(0f, 1.5f, -3.5f), new Vector3(0f, 1.5f, 0f), 48f, 1 << k_LayerLayers, new[] { 5, 10 }, k_ForwardRenderer);
    }

    static string PixelStats(Texture2D tex, out float rL, out float gL, out float bL, out float rR, out float gR, out float bR)
    {
        var pixels = tex.GetPixels32();
        int w = tex.width, h = tex.height;
        long sumRL = 0, sumGL = 0, sumBL = 0, cntL = 0;
        long sumRR = 0, sumGR = 0, sumBR = 0, cntR = 0;
        for (int y = 0; y < h; y++)
        {
            for (int x = 0; x < w; x++)
            {
                var c = pixels[y * w + x];
                if (c.r == 0 && c.g == 0 && c.b == 0) continue;
                if (x < w / 2) { sumRL += c.r; sumGL += c.g; sumBL += c.b; cntL++; }
                else { sumRR += c.r; sumGR += c.g; sumBR += c.b; cntR++; }
            }
        }
        rL = cntL > 0 ? sumRL / (float)cntL : 0f;
        gL = cntL > 0 ? sumGL / (float)cntL : 0f;
        bL = cntL > 0 ? sumBL / (float)cntL : 0f;
        rR = cntR > 0 ? sumRR / (float)cntR : 0f;
        gR = cntR > 0 ? sumGR / (float)cntR : 0f;
        bR = cntR > 0 ? sumBR / (float)cntR : 0f;
        return $"{cntL}+{cntR} L({rL:0},{gL:0},{bL:0}) R({rR:0},{gR:0},{bR:0})";
    }

    void CaptureFrame(int frame)
    {
        var dir = Environment.GetEnvironmentVariable("VFX_LIT_PROBES_OUT");
        var active = RenderTexture.active;
        foreach (var stage in m_Stages)
        {
            if (Array.IndexOf(stage.Frames, frame) < 0) continue;
            RenderTexture.active = stage.Camera.targetTexture;
            m_Shot.ReadPixels(new Rect(0f, 0f, k_Size, k_Size), 0, 0);
            m_Shot.Apply();
            if (!string.IsNullOrEmpty(dir))
            {
                var png = $"{stage.Key}-f{frame:000}.png";
                File.WriteAllBytes(Path.Combine(dir, png), m_Shot.EncodeToPNG());
            }
            PixelStats(m_Shot, out float rL, out float gL, out float bL, out float rR, out float gR, out float bR);
            // Record coarse non-zero coverage & dominant channel checks for key controls.
            Rec($"shot/{stage.Key}/f{frame:000}/nonzero", ((rL + gL + bL + rR + gR + bR) > 0f).ToString());
        }
        RenderTexture.active = active;
    }

    void Update()
    {
        if (m_Done) return;
        m_Frame++;

        if (m_Frame == 5)
        {
            Rec("kw PROBE_VOLUMES_L1", Shader.IsKeywordEnabled("PROBE_VOLUMES_L1").ToString());
            Rec("kw PROBE_VOLUMES_L2", Shader.IsKeywordEnabled("PROBE_VOLUMES_L2").ToString());
            Rec("kw EVALUATE_SH_VERTEX", Shader.IsKeywordEnabled("EVALUATE_SH_VERTEX").ToString());
            Rec("kw EVALUATE_SH_MIXED", Shader.IsKeywordEnabled("EVALUATE_SH_MIXED").ToString());
            if (m_IsApv)
            {
                var vol = ProbeReferenceVolume.instance;
                Rec("apv initialized", vol.isInitialized.ToString());
                Rec("apv data loaded", vol.DataHasBeenLoaded().ToString());
                Rec("apv sh bands", vol.shBands.ToString());
            }
        }

        CaptureFrame(m_Frame);

        if (!m_IsApv)
        {
            // Move emitters after capturing frame 5 -> center for frame 10 -> right for frame 15.
            if (m_Frame == 5)
            {
                Rec("outsideHullStrategy f005", GraphicsSettings.lightProbeOutsideHullStrategy.ToString());
                LightProbes.GetInterpolatedProbe(new Vector3(-6.0f, 1.5f, 0f), null, out var shAmb);
                Rec("probe dc outside ambient", $"{F(shAmb[0, 0])},{F(shAmb[1, 0])},{F(shAmb[2, 0])}");
            }
            else if (m_Frame == 6)
            {
                m_QuadMoveVfx.transform.position = new Vector3(0f, 1.5f, 0f);
                m_QuadMoveCam.transform.position = new Vector3(0f, 1.5f, -2.5f);
                GraphicsSettings.lightProbeOutsideHullStrategy = LightProbeOutsideHullStrategy.kLightProbeSearchTetrahedralHull;
            }
            else if (m_Frame == 10)
            {
                Rec("outsideHullStrategy f010", GraphicsSettings.lightProbeOutsideHullStrategy.ToString());
                LightProbes.GetInterpolatedProbe(new Vector3(-6.0f, 1.5f, 0f), null, out var shHull);
                Rec("probe dc outside hull", $"{F(shHull[0, 0])},{F(shHull[1, 0])},{F(shHull[2, 0])}");
            }
            else if (m_Frame == 11)
            {
                GraphicsSettings.lightProbeOutsideHullStrategy = LightProbeOutsideHullStrategy.kLightProbeUseAmbientProbe;
                m_QuadMoveVfx.transform.position = new Vector3(2.5f, 1.5f, 0f);
                m_QuadMoveCam.transform.position = new Vector3(2.5f, 1.5f, -2.5f);
                m_MeshMoveVfx.transform.position = new Vector3(2.5f, 1.5f, 0f);
                m_MeshMoveCam.transform.position = new Vector3(2.5f, 1.5f, -2.5f);
            }
            else if (m_Frame == 16)
            {
                // Fallback control: remove light probes and set a vivid magenta flat ambient.
                LightmapSettings.lightProbes = null;
                RenderSettings.ambientMode = AmbientMode.Flat;
                RenderSettings.ambientLight = new Color(0.8f, 0.05f, 0.75f, 1f);
            }
            if (m_Frame < 21) return;
        }
        else
        {
            // Swap rendering layer masks after frame 5 -> captured at frame 10.
            if (m_Frame == 6)
            {
                m_LayerLeftR.renderingLayerMask = 1u << 1;
                m_LayerRightR.renderingLayerMask = 1u << 0;
            }
            if (m_Frame < 11) return;
        }

        m_Done = true;
        m_Out.Append("{\"k\": \"complete\", \"v\": true}\n");
        var dir = Environment.GetEnvironmentVariable("VFX_LIT_PROBES_OUT");
        if (!string.IsNullOrEmpty(dir)) File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
        EditorApplication.ExitPlaymode();
        EditorApplication.Exit(0);
    }
}
#endif
