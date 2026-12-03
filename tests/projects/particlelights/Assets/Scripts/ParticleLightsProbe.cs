using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Measures ParticleSystem.LightsModule rendering in the Built-in RP.</summary>
public sealed class ParticleLightsProbe : MonoBehaviour
{
    const int Width = 128;
    const int Height = 64;
    static readonly float[] StripX = { -3.0f, -1.8f, -0.6f, 0.6f, 1.8f, 3.0f };

    readonly StringBuilder m_Out = new StringBuilder();
    Camera m_Cam;
    RenderTexture m_Rt;
    Texture2D m_ReadTex;
    GameObject m_Wall;
    Material m_WallMat;
    Material m_InvisibleParticleMat;
    Texture2D m_ClearTex;
    Mesh m_UnitQuad;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        var go = new GameObject("ParticleLightsProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<ParticleLightsProbe>();
    }

    static string F(float v) => v.ToString("0.000", CultureInfo.InvariantCulture);

    void RecordRaw(string key, string jsonValue)
    {
        m_Out.Append("{\"k\":\"")
             .Append(key.Replace("\\", "\\\\").Replace("\"", "\\\""))
             .Append("\",\"v\":")
             .Append(jsonValue)
             .Append("}\n");
    }

    void RecordRgb(string key, Color c) =>
        RecordRaw(key, "[" + F(c.r) + "," + F(c.g) + "," + F(c.b) + "]");

    void RecordStripR(string key, Color[] cols)
    {
        var sb = new StringBuilder();
        sb.Append('[');
        for (int i = 0; i < cols.Length; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(F(cols[i].r));
        }
        sb.Append(']');
        RecordRaw(key, sb.ToString());
    }

    void RecordInt(string key, int value) =>
        RecordRaw(key, value.ToString(CultureInfo.InvariantCulture));

    Color RenderAndSample(float worldX = 0f, float worldY = 0f)
    {
        m_Cam.Render();
        var prev = RenderTexture.active;
        RenderTexture.active = m_Rt;
        m_ReadTex.ReadPixels(new Rect(0, 0, Width, Height), 0, 0, false);
        m_ReadTex.Apply(false, false);
        RenderTexture.active = prev;
        int px = Mathf.Clamp(Mathf.RoundToInt(((worldX + 4f) / 8f) * (Width - 1)), 0, Width - 1);
        int py = Mathf.Clamp(Mathf.RoundToInt(((worldY + 2f) / 4f) * (Height - 1)), 0, Height - 1);
        return m_ReadTex.GetPixel(px, py);
    }

    Color[] RenderAndSampleStrip()
    {
        m_Cam.Render();
        var prev = RenderTexture.active;
        RenderTexture.active = m_Rt;
        m_ReadTex.ReadPixels(new Rect(0, 0, Width, Height), 0, 0, false);
        m_ReadTex.Apply(false, false);
        RenderTexture.active = prev;
        var res = new Color[StripX.Length];
        int py = Height / 2;
        for (int i = 0; i < StripX.Length; i++)
        {
            int px = Mathf.Clamp(Mathf.RoundToInt(((StripX[i] + 4f) / 8f) * (Width - 1)), 0, Width - 1);
            res[i] = m_ReadTex.GetPixel(px, py);
        }
        return res;
    }

    Light MakeTemplate(LightType type, Color color, float intensity, float range, bool enabled = true, bool activeGo = true)
    {
        var go = new GameObject("TemplateLight");
        go.transform.position = new Vector3(200f, 200f, 200f);
        var l = go.AddComponent<Light>();
        l.type = type;
        l.color = color;
        l.intensity = intensity;
        l.range = range;
        l.renderMode = LightRenderMode.ForcePixel;
        l.shadows = LightShadows.None;
        l.enabled = enabled;
        go.SetActive(activeGo);
        return l;
    }

    ParticleSystem MakeSystem(string name, Light template, Action<ParticleSystem, ParticleSystemRenderer> configure)
    {
        var go = new GameObject(name);
        var ps = go.AddComponent<ParticleSystem>();
        var r = go.GetComponent<ParticleSystemRenderer>();
        ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        ps.useAutoRandomSeed = false;
        ps.randomSeed = 42u;
        var m = ps.main;
        m.loop = false;
        m.playOnAwake = false;
        m.duration = 10f;
        m.startLifetime = 10f;
        m.startSpeed = 0f;
        m.startSize = 1f;
        m.startColor = Color.white;
        m.simulationSpace = ParticleSystemSimulationSpace.World;
        var e = ps.emission;
        e.enabled = false;
        var sh = ps.shape;
        sh.enabled = false;
        var l = ps.lights;
        l.enabled = true;
        l.light = template;
        l.ratio = 1f;
        l.useRandomDistribution = false;
        l.useParticleColor = true;
        l.sizeAffectsRange = false;
        l.alphaAffectsIntensity = false;
        l.range = 1f;
        l.intensity = 1f;
        l.maxLights = 20;
        r.sharedMaterial = m_InvisibleParticleMat;
        r.renderMode = ParticleSystemRenderMode.Billboard;
        configure?.Invoke(ps, r);
        return ps;
    }

    static void EmitOne(ParticleSystem ps, Vector3 pos, Vector3 vel, Color32 color, float size = 1f, Vector3? size3D = null, float life = 10f)
    {
        var ep = new ParticleSystem.EmitParams
        {
            position = pos,
            velocity = vel,
            startColor = color,
            startLifetime = life,
            applyShapeToPosition = false,
        };
        if (size3D.HasValue) ep.startSize3D = size3D.Value;
        else ep.startSize = size;
        ps.Emit(ep, 1);
    }

    static void Cleanup(ParticleSystem ps, Light template)
    {
        if (ps != null) DestroyImmediate(ps.gameObject);
        if (template != null) DestroyImmediate(template.gameObject);
    }

    IEnumerator Start()
    {
        // Let frame 0 complete so Editor Play mode does not reset our RenderTexture.
        yield return null;

        // Clear any existing scene lights/cameras.
        foreach (var existingLight in FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            existingLight.enabled = false;

        QualitySettings.pixelLightCount = 8;
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = Color.black;
        RenderSettings.skybox = null;
        RenderSettings.sun = null;

        m_Rt = new RenderTexture(Width, Height, 16, RenderTextureFormat.ARGB32);
        m_Rt.Create();
        m_ReadTex = new Texture2D(Width, Height, TextureFormat.RGBA32, false);

        var camGo = new GameObject("ProbeCam");
        camGo.transform.position = new Vector3(0f, 0f, -5f);
        camGo.transform.rotation = Quaternion.identity;
        m_Cam = camGo.AddComponent<Camera>();
        m_Cam.enabled = false;
        m_Cam.orthographic = true;
        m_Cam.orthographicSize = 2f;
        m_Cam.aspect = (float)Width / Height;
        m_Cam.nearClipPlane = 0.1f;
        m_Cam.farClipPlane = 20f;
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = Color.black;
        m_Cam.renderingPath = RenderingPath.Forward;
        m_Cam.targetTexture = m_Rt;

        m_Wall = GameObject.CreatePrimitive(PrimitiveType.Quad);
        m_Wall.name = "LitWall";
        m_Wall.transform.position = new Vector3(0f, 0f, 0f);
        m_Wall.transform.rotation = Quaternion.identity;
        m_Wall.transform.localScale = new Vector3(16f, 8f, 1f);
        m_WallMat = new Material(Shader.Find("Legacy Shaders/Diffuse"));
        m_WallMat.color = Color.white;
        m_Wall.GetComponent<MeshRenderer>().sharedMaterial = m_WallMat;
        m_UnitQuad = m_Wall.GetComponent<MeshFilter>().sharedMesh;

        m_ClearTex = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        m_ClearTex.SetPixel(0, 0, new Color(0f, 0f, 0f, 0f));
        m_ClearTex.Apply();
        m_InvisibleParticleMat = new Material(Shader.Find("Legacy Shaders/Particles/Alpha Blended"));
        m_InvisibleParticleMat.mainTexture = m_ClearTex;

        // 0. Baseline unlit wall (sanity check: must be black).
        RecordRgb("base.unlit", RenderAndSample());

        // 1. useParticleColor true vs false with non-white template color (0.2, 0.8, 0.4).
        {
            var tpl = MakeTemplate(LightType.Point, new Color(0.2f, 0.8f, 0.4f, 1f), 2f, 3f);
            var ps = MakeSystem("ps_color_on", tpl, (s, r) => { var l = s.lights; l.useParticleColor = true; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 64, 128, 255));
            yield return null;
            RecordRgb("color.useParticleColorTrue", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, new Color(0.2f, 0.8f, 0.4f, 1f), 2f, 3f);
            var ps = MakeSystem("ps_color_off", tpl, (s, r) => { var l = s.lights; l.useParticleColor = false; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 64, 128, 255));
            yield return null;
            RecordRgb("color.useParticleColorFalse", RenderAndSample());
            Cleanup(ps, tpl);
        }

        // 2. colorOverLifetime affects particle light when useParticleColor = true.
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_col", tpl, (s, r) =>
            {
                var col = s.colorOverLifetime;
                col.enabled = true;
                var grad = new Gradient();
                grad.SetKeys(
                    new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.blue, 1f) },
                    new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(1f, 1f) });
                col.color = grad;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255), life: 100f);
            // Long lifetime keeps age at 0.500 across any single frame delta for byte-identical captures.
            var buf = new ParticleSystem.Particle[1];
            ps.GetParticles(buf);
            buf[0].remainingLifetime = 50f;
            ps.SetParticles(buf, 1);
            yield return null;
            RecordRgb("color.overLifetimeMid", RenderAndSample());
            Cleanup(ps, tpl);
        }

        // 3. Template states: disabled Light, inactive GameObject, Baked (unbaked vs baked output), Directional, cullingMask.
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f, enabled: false, activeGo: true);
            var ps = MakeSystem("ps_tpl_disabled", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 180, 60, 255));
            yield return null;
            RecordRgb("template.disabled", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f, enabled: true, activeGo: false);
            var ps = MakeSystem("ps_tpl_inactive", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(60, 180, 255, 255));
            yield return null;
            RecordRgb("template.inactiveGo", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f, enabled: false);
            tpl.lightmapBakeType = LightmapBakeType.Baked;
            var ps = MakeSystem("ps_tpl_baked_unbaked", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("template.bakedUnbaked", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f, enabled: false);
            tpl.lightmapBakeType = LightmapBakeType.Baked;
            tpl.bakingOutput = new LightBakingOutput
            {
                isBaked = true,
                lightmapBakeType = LightmapBakeType.Baked,
            };
            var ps = MakeSystem("ps_tpl_baked", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("template.baked", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Directional, Color.white, 2f, 3f, enabled: false);
            var ps = MakeSystem("ps_tpl_dir", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.forward, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("template.directional", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            m_Wall.layer = 8;
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            tpl.cullingMask = ~(1 << 8);
            var ps = MakeSystem("ps_tpl_mask", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("template.cullingMaskExcluded", RenderAndSample());
            tpl.cullingMask = 1 << 8;
            yield return null;
            RecordRgb("template.cullingMaskIncluded", RenderAndSample());
            m_Wall.layer = 0;
            Cleanup(ps, tpl);
        }

        // 4. alphaAffectsIntensity on vs off.
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_alpha_on", tpl, (s, r) => { var l = s.lights; l.alphaAffectsIntensity = true; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 64));
            yield return null;
            RecordRgb("alpha.on", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_alpha_off", tpl, (s, r) => { var l = s.lights; l.alphaAffectsIntensity = false; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 64));
            yield return null;
            RecordRgb("alpha.off", RenderAndSample());
            Cleanup(ps, tpl);
        }

        // 5. sizeAffectsRange: 1D, 3D billboard (sqrt(x*y) = 0.632), 3D mesh (cbrt(x*y*z) = 1.170), transform scale.
        // Light at z = -0.8, template.range = 1.0 -> range 0.632 misses wall (0.8), range 1.170 hits wall!
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_1d_small", tpl, (s, r) => { var l = s.lights; l.sizeAffectsRange = true; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.8f), Vector3.zero, new Color32(255, 255, 255, 255), size: 0.6f);
            yield return null;
            RecordRgb("size.1dMiss", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_1d_big", tpl, (s, r) => { var l = s.lights; l.sizeAffectsRange = true; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.8f), Vector3.zero, new Color32(255, 255, 255, 255), size: 1.8f);
            yield return null;
            RecordRgb("size.1dHit", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_3d_bb", tpl, (s, r) =>
            {
                var m = s.main; m.startSize3D = true;
                var l = s.lights; l.sizeAffectsRange = true;
                r.renderMode = ParticleSystemRenderMode.Billboard;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.8f), Vector3.zero, new Color32(255, 255, 255, 255), size3D: new Vector3(0.2f, 2.0f, 4.0f));
            yield return null;
            RecordRgb("size.3dBillboard", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // In-range 3D billboard control: d = 0.5 < sqrt(0.2*2.0) = 0.6325, while size.x = 0.2 < 0.5.
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_3d_bb_hit", tpl, (s, r) =>
            {
                var m = s.main; m.startSize3D = true;
                var l = s.lights; l.sizeAffectsRange = true;
                r.renderMode = ParticleSystemRenderMode.Billboard;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255), size3D: new Vector3(0.2f, 2.0f, 4.0f));
            yield return null;
            RecordRgb("size.3dBillboardHit", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // 3D size supplied via EmitParams.startSize3D while main.startSize3D == false.
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_3d_ep_only", tpl, (s, r) =>
            {
                var m = s.main; m.startSize3D = false;
                var l = s.lights; l.sizeAffectsRange = true;
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_UnitQuad;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.8f), Vector3.zero, new Color32(255, 255, 255, 255), size3D: new Vector3(0.2f, 2.0f, 4.0f));
            yield return null;
            RecordRgb("size.3dEmitParamsOnly", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 1.0f);
            var ps = MakeSystem("ps_size_3d_mesh", tpl, (s, r) =>
            {
                var m = s.main; m.startSize3D = true;
                var l = s.lights; l.sizeAffectsRange = true;
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_UnitQuad;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.8f), Vector3.zero, new Color32(255, 255, 255, 255), size3D: new Vector3(0.2f, 2.0f, 4.0f));
            yield return null;
            RecordRgb("size.3dMesh", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Non-uniform transform scale (1, 4, 2) -> cbrt(8) = 2.0 -> unsaturated intensity 0.8 pins cbrt over arithmetic mean (2.333) and max (4.0).
            var tpl = MakeTemplate(LightType.Point, Color.white, 0.8f, 1.0f);
            var ps = MakeSystem("ps_scale", tpl, (s, r) =>
            {
                var m = s.main; m.scalingMode = ParticleSystemScalingMode.Hierarchy;
            });
            ps.transform.localScale = new Vector3(1f, 4f, 2f);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -1.2f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("scale.nonUniform", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Zero transform scale with huge template range: checks whether scale is clamped to 1e-5 or collapses range to 0.
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 100000f);
            var ps = MakeSystem("ps_scale_zero", tpl, (s, r) =>
            {
                var m = s.main; m.scalingMode = ParticleSystemScalingMode.Hierarchy;
            });
            ps.transform.localScale = Vector3.zero;
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("scale.zeroLargeRange", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Local scaling mode under a scaled parent (2,2,2): distinguishes EmitterScale() (1.0) from lossyScale (2.0).
            var parent = new GameObject("ps_scale_local_parent");
            parent.transform.localScale = new Vector3(2f, 2f, 2f);
            var tpl = MakeTemplate(LightType.Point, Color.white, 0.8f, 1.0f);
            var ps = MakeSystem("ps_scale_local", tpl, (s, r) =>
            {
                var m = s.main; m.scalingMode = ParticleSystemScalingMode.Local;
            });
            ps.transform.SetParent(parent.transform, false);
            ps.transform.localScale = Vector3.one;
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -1.2f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("scale.localParentScaled", RenderAndSample());
            Cleanup(ps, tpl);
            Destroy(parent);
        }

        // 6. Spot light orientation along velocity (+Z hits wall, +X misses center, zero vel falls back to +Z).
        {
            var tpl = MakeTemplate(LightType.Spot, Color.white, 4f, 4f);
            tpl.spotAngle = 35f;
            var ps = MakeSystem("ps_spot_fwd", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -1.2f), new Vector3(0f, 0f, 0.5f), new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("spot.velForward", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Spot, Color.white, 4f, 4f);
            tpl.spotAngle = 35f;
            var ps = MakeSystem("ps_spot_right", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -1.2f), new Vector3(0.5f, 0f, 0f), new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("spot.velRight", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Spot, Color.white, 4f, 4f);
            tpl.spotAngle = 35f;
            var ps = MakeSystem("ps_spot_zero", tpl, null);
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -1.2f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("spot.velZero", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Local simulation space rotated -90 deg Y: zero velocity fallback +X becomes world +Z (hits wall).
            var tpl = MakeTemplate(LightType.Spot, Color.white, 4f, 4f);
            tpl.spotAngle = 35f;
            var ps = MakeSystem("ps_spot_local_rot", tpl, (s, r) =>
            {
                var m = s.main; m.simulationSpace = ParticleSystemSimulationSpace.Local;
            });
            ps.transform.position = new Vector3(0f, 0f, -1.2f);
            ps.transform.rotation = Quaternion.Euler(0f, -90f, 0f);
            ps.Play();
            EmitOne(ps, Vector3.zero, Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("spot.localRotatedZeroVel", RenderAndSample());
            Cleanup(ps, tpl);
        }

        // 7. Distribution: non-random ratio 0.5, non-random ratio 0.34, seeded random ratio 0.5, maxLights = 2, birth persistence.
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_half", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 0.5f;
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
                EmitOne(ps, new Vector3(StripX[i], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordStripR("dist.nonRandomHalf", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_third", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 0.34f;
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
                EmitOne(ps, new Vector3(StripX[i], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordStripR("dist.nonRandomThird", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_rand", tpl, (s, r) =>
            {
                s.randomSeed = 12345u;
                var l = s.lights; l.useRandomDistribution = true; l.ratio = 0.5f;
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
                EmitOne(ps, new Vector3(StripX[i], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordStripR("dist.randomSeeded", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            // Single Emit(6) batch draws sequentially from the module RNG; SetParticles spaces positions while keeping light flags.
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_rand_batch", tpl, (s, r) =>
            {
                s.randomSeed = 12345u;
                var l = s.lights; l.useRandomDistribution = true; l.ratio = 0.5f;
            });
            ps.Play();
            ps.Emit(StripX.Length);
            var buf = new ParticleSystem.Particle[StripX.Length];
            int n = ps.GetParticles(buf);
            for (int i = 0; i < n; i++)
                buf[i].position = new Vector3(StripX[i], 0f, -0.35f);
            ps.SetParticles(buf, n);
            yield return null;
            RecordStripR("dist.randomSeededBatch", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_max", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 1f; l.maxLights = 2;
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
                EmitOne(ps, new Vector3(StripX[i], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordStripR("dist.maxLights2", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            // Control for maxLights with zero-alpha particles ahead of opaque particles (alphaAffectsIntensity = true).
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_max_zero_alpha", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 1f; l.maxLights = 2; l.alphaAffectsIntensity = true;
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
                EmitOne(ps, new Vector3(StripX[i], 0f, -0.35f), Vector3.zero,
                    new Color32(255, 255, 255, (byte)(i < 2 ? 0 : 255)));
            yield return null;
            RecordStripR("dist.maxLightsZeroAlpha", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            // Control for non-random distribution on an unaligned batch (m_Count == 1 before Emit(5)).
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_nonrand_unaligned_emit", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 0f;
            });
            ps.Play();
            EmitOne(ps, new Vector3(StripX[0], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            var lm = ps.lights;
            lm.ratio = 0.5f;
            ps.Emit(5);
            var buf = new ParticleSystem.Particle[StripX.Length];
            int n = ps.GetParticles(buf);
            for (int i = 0; i < n; i++)
            {
                buf[i].position = new Vector3(StripX[i], 0f, -0.35f);
                buf[i].velocity = Vector3.zero;
                buf[i].startColor = new Color32(255, 255, 255, 255);
                buf[i].startSize = 1f;
            }
            ps.SetParticles(buf, n);
            yield return null;
            RecordStripR("dist.nonRandomUnalignedEmit", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            // Control for non-random distribution on an unaligned Emit(EmitParams, 5) batch (m_Count == 1 before Emit(ep, 5)).
            var tpl = MakeTemplate(LightType.Point, Color.white, 3f, 0.55f);
            var ps = MakeSystem("ps_dist_nonrand_unaligned_ep", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 0f;
            });
            ps.Play();
            EmitOne(ps, new Vector3(StripX[0], 0f, -0.35f), Vector3.zero, new Color32(255, 255, 255, 255));
            var lm = ps.lights;
            lm.ratio = 0.5f;
            var ep = new ParticleSystem.EmitParams
            {
                position = new Vector3(0f, 0f, -0.35f),
                velocity = Vector3.zero,
                startColor = new Color32(255, 255, 255, 255),
                startSize = 1f,
                startLifetime = 10f,
                applyShapeToPosition = false,
            };
            ps.Emit(ep, 5);
            var buf = new ParticleSystem.Particle[StripX.Length];
            int n = ps.GetParticles(buf);
            for (int i = 0; i < n; i++)
                buf[i].position = new Vector3(StripX[i], 0f, -0.35f);
            ps.SetParticles(buf, n);
            yield return null;
            RecordStripR("dist.nonRandomUnalignedEmitParams", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            // Light attachment is decided at birth: setting ratio = 0 after emission keeps existing particle lit.
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_dist_persist", tpl, (s, r) =>
            {
                var l = s.lights; l.useRandomDistribution = false; l.ratio = 1f;
            });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            var lm = ps.lights;
            lm.ratio = 0f;
            yield return null;
            RecordRgb("dist.persistAfterRatioZero", RenderAndSample());
            Cleanup(ps, tpl);
        }

        // 8. Seeded TwoConstants range & intensity curves (explicit particle randomSeed so independent of initial RNG).
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 1.5f, 0.55f);
            var ps = MakeSystem("ps_curve_range", tpl, (s, r) =>
            {
                var l = s.lights;
                l.range = new ParticleSystem.MinMaxCurve(0.4f, 1.2f);
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
            {
                var ep = new ParticleSystem.EmitParams
                {
                    position = new Vector3(StripX[i], 0f, -0.38f),
                    velocity = Vector3.zero,
                    startColor = new Color32(255, 255, 255, 255),
                    startSize = 1f,
                    startLifetime = 10f,
                    randomSeed = (uint)(1001 + i * 7919),
                    applyShapeToPosition = false,
                };
                ps.Emit(ep, 1);
            }
            yield return null;
            RecordStripR("curve.rangeTwoConst", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 1.0f, 0.55f);
            var ps = MakeSystem("ps_curve_intensity", tpl, (s, r) =>
            {
                var l = s.lights;
                l.intensity = new ParticleSystem.MinMaxCurve(0.2f, 3.0f);
            });
            ps.Play();
            for (int i = 0; i < StripX.Length; i++)
            {
                var ep = new ParticleSystem.EmitParams
                {
                    position = new Vector3(StripX[i], 0f, -0.35f),
                    velocity = Vector3.zero,
                    startColor = new Color32(255, 255, 255, 255),
                    startSize = 1f,
                    startLifetime = 10f,
                    randomSeed = (uint)(2003 + i * 7919),
                    applyShapeToPosition = false,
                };
                ps.Emit(ep, 1);
            }
            yield return null;
            RecordStripR("curve.intensityTwoConst", RenderAndSampleStrip());
            Cleanup(ps, tpl);
        }

        // 9. Lifecycle: renderer disabled, Simulate while stopped, StopEmittingAndClear, FindObjectsByType<Light>.
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_life_render_off", tpl, (s, r) => { r.enabled = false; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("life.rendererDisabled", RenderAndSample());
            ps.GetComponent<ParticleSystemRenderer>().enabled = true;
            yield return null;
            RecordRgb("life.rendererReenabled", RenderAndSample());
            int beforeFind = FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None).Length;
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            yield return null;
            RecordRgb("life.afterStopClear", RenderAndSample());
            int afterFind = FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None).Length;
            RecordInt("life.findLightsDelta", beforeFind - afterFind);
            Cleanup(ps, tpl);
        }
        {
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_life_sim", tpl, null);
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            ps.Simulate(0.05f, false, false);
            RecordRgb("life.simulateImmediate", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Tiny template intensity (< 0.001) scaled up by LightsModule.intensity multiplier -> product 1.0.
            var tpl = MakeTemplate(LightType.Point, Color.white, 0.0005f, 3f);
            var ps = MakeSystem("ps_tiny_tpl_intensity", tpl, (s, r) => { var l = s.lights; l.intensity = 2000f; });
            ps.Play();
            EmitOne(ps, new Vector3(0f, 0f, -0.5f), Vector3.zero, new Color32(255, 255, 255, 255));
            yield return null;
            RecordRgb("template.tinyIntensityScaledUp", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // New particle added via SetParticles on an empty system with lights enabled.
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_setparticles_new", tpl, null);
            ps.Play();
            var arr = new[]
            {
                new ParticleSystem.Particle
                {
                    position = new Vector3(0f, 0f, -0.5f),
                    velocity = Vector3.zero,
                    startColor = new Color32(255, 255, 255, 255),
                    startSize = 1f,
                    remainingLifetime = 10f,
                    startLifetime = 10f,
                    randomSeed = 1234u,
                },
            };
            ps.SetParticles(arr, 1);
            yield return null;
            RecordRgb("dist.setParticlesNewSlot", RenderAndSample());
            Cleanup(ps, tpl);
        }
        {
            // Particle emitted via 1-arg Emit(Particle) on an empty system with lights enabled.
            var tpl = MakeTemplate(LightType.Point, Color.white, 2f, 3f);
            var ps = MakeSystem("ps_emit_particle", tpl, null);
            ps.Play();
            var p = new ParticleSystem.Particle
            {
                position = new Vector3(0f, 0f, -0.5f),
                velocity = Vector3.zero,
                startColor = new Color32(255, 255, 255, 255),
                startSize = 1f,
                remainingLifetime = 10f,
                startLifetime = 10f,
                randomSeed = 5678u,
            };
#pragma warning disable 618
            ps.Emit(p);
#pragma warning restore 618
            yield return null;
            RecordRgb("dist.emitLegacyParticle", RenderAndSample());
            Cleanup(ps, tpl);
        }

        RecordRaw("complete", "true");
        string outDir = Environment.GetEnvironmentVariable("PARTICLE_LIGHTS_OUT");
        if (!string.IsNullOrEmpty(outDir))
        {
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
