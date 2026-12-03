using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Measures <see cref="Light.layerShadowCullDistances"/> API semantics and shadow caster culling
/// across Built-in RP and a minimal SRP (directional, spot, and point lights; planar vs spherical
/// culling; interaction with <see cref="Camera.layerCullDistances"/>; zero fallback and negative
/// values). Writes <c>values.jsonl</c> into <c>LIGHT_LAYER_SHADOW_CULL_OUT</c> and exits.
/// </summary>
public sealed class LightLayerShadowCullProbe : MonoBehaviour
{
    const int LayerA = 8;
    const int LayerB = 9;
    const int LayerD = 10;
    const int GroundLayer = 0;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("LightLayerShadowCullProbe").AddComponent<LightLayerShadowCullProbe>();

    static string Esc(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
    static string F(float v) => float.IsNaN(v) ? "NaN" : float.IsPositiveInfinity(v) ? "Inf" : float.IsNegativeInfinity(v) ? "-Inf" : v.ToString("R", CultureInfo.InvariantCulture);

    void RecStr(string key, string val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":\"").Append(Esc(val)).Append("\"}\n");

    void RecBool(string key, bool val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(val ? "true" : "false").Append("}\n");

    void RecInt(string key, int val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(val.ToString(CultureInfo.InvariantCulture)).Append("}\n");

    void RecFloat(string key, float val) =>
        m_Out.Append("{\"k\":\"").Append(Esc(key)).Append("\",\"v\":").Append(F(val)).Append("}\n");

    void RecBounds(string key, bool ok, Bounds b)
    {
        if (!ok)
        {
            RecStr(key, "none");
            return;
        }
        RecStr(key, string.Format(CultureInfo.InvariantCulture, "ok:{0:F2},{1:F2},{2:F2}|{3:F2},{4:F2},{5:F2}",
            b.center.x, b.center.y, b.center.z, b.size.x, b.size.y, b.size.z));
    }

    GameObject MakeCaster(string name, int layer, Vector3 pos, Vector3 scale, Material mat)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.layer = layer;
        go.transform.position = pos;
        go.transform.localScale = scale;
        var mr = go.GetComponent<MeshRenderer>();
        mr.sharedMaterial = mat;
        mr.shadowCastingMode = ShadowCastingMode.ShadowsOnly;
        mr.receiveShadows = false;
        m_Owned.Add(go);
        return go;
    }

    IEnumerator Start()
    {
        yield return null;

        int exitCode = 0;
        var prevPipeline = GraphicsSettings.defaultRenderPipeline;
        var prevShadows = QualitySettings.shadows;
        float prevShadowDist = QualitySettings.shadowDistance;
        int prevCascades = QualitySettings.shadowCascades;
        var prevShadowRes = QualitySettings.shadowResolution;
        var prevAmbientMode = RenderSettings.ambientMode;
        var prevAmbientLight = RenderSettings.ambientLight;
        float prevReflIntensity = RenderSettings.reflectionIntensity;
        var prevSkybox = RenderSettings.skybox;

        try
        {
            // Deactivate scene lights so only our probe lights participate.
            foreach (var l in FindObjectsByType<Light>(FindObjectsInactive.Exclude, FindObjectsSortMode.None))
                l.gameObject.SetActive(false);

            ProbeApi();
            ProbeCulling();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            var dir = Environment.GetEnvironmentVariable("LIGHT_LAYER_SHADOW_CULL_OUT");
            if (!string.IsNullOrEmpty(dir))
            {
                Directory.CreateDirectory(dir);
                File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            }
            else
            {
                Debug.Log(m_Out.ToString());
            }
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            exitCode = 1;
        }
        finally
        {
            ShadowCullSrpAsset.OnParams = null;
            ShadowCullSrpAsset.OnCull = null;
            GraphicsSettings.defaultRenderPipeline = prevPipeline;
            QualitySettings.shadows = prevShadows;
            QualitySettings.shadowDistance = prevShadowDist;
            QualitySettings.shadowCascades = prevCascades;
            QualitySettings.shadowResolution = prevShadowRes;
            RenderSettings.ambientMode = prevAmbientMode;
            RenderSettings.ambientLight = prevAmbientLight;
            RenderSettings.reflectionIntensity = prevReflIntensity;
            RenderSettings.skybox = prevSkybox;
            foreach (var obj in m_Owned)
                if (obj != null) DestroyImmediate(obj);
            m_Owned.Clear();
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(exitCode);
#else
        Application.Quit(exitCode);
#endif
    }

    void ProbeApi()
    {
        var go = new GameObject("ApiLight");
        m_Owned.Add(go);
        var light = go.AddComponent<Light>();
        light.type = LightType.Directional;

        var d0 = light.layerShadowCullDistances;
        RecInt("api.default.len", d0.Length);
        float sum0 = 0f;
        for (int i = 0; i < d0.Length; i++) sum0 += Mathf.Abs(d0[i]);
        RecFloat("api.default.absSum", sum0);

        // Getter copy isolation.
        d0[LayerA] = 77f;
        RecFloat("api.getCopyIsolation", light.layerShadowCullDistances[LayerA]);

        // Set 32 values including positive, zero, negative; verify setter copy isolation.
        var vals = new float[32];
        vals[0] = 1.5f;
        vals[LayerA] = 12.25f;
        vals[LayerB] = -3.5f;
        vals[31] = 42f;
        light.layerShadowCullDistances = vals;
        vals[LayerA] = 999f;
        var rb = light.layerShadowCullDistances;
        RecStr("api.set32", string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}|{3}|{4}",
            F(rb[0]), F(rb[LayerA]), F(rb[LayerB]), F(rb[LayerD]), F(rb[31])));

        // Invalid lengths throw ArgumentException and keep existing values intact.
        foreach (int badLen in new[] { 1, 31, 33 })
        {
            string res;
            try
            {
                light.layerShadowCullDistances = new float[badLen];
                res = "ok";
            }
            catch (Exception e)
            {
                res = e.GetType().Name + ":" + e.Message;
            }
            RecStr("api.invalid." + badLen, res);
        }
        RecFloat("api.afterInvalid.layerA", light.layerShadowCullDistances[LayerA]);

        // Instantiate: does Unity clone layerShadowCullDistances?
        var cloneGo = Instantiate(go);
        m_Owned.Add(cloneGo);
        var cloneLight = cloneGo.GetComponent<Light>();
        var cloneD = cloneLight.layerShadowCullDistances;
        RecStr("api.instantiate", string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}",
            F(cloneD[0]), F(cloneD[LayerA]), F(cloneD[LayerB])));
        // Mutating original does not mutate clone.
        light.layerShadowCullDistances = null;
        RecFloat("api.setNull.layerA", light.layerShadowCullDistances[LayerA]);
        RecFloat("api.instantiate.isolation", cloneLight.layerShadowCullDistances[LayerA]);

        // Empty array clears all distances to 0.
        var vals2 = new float[32];
        vals2[LayerA] = 9f;
        light.layerShadowCullDistances = vals2;
        RecFloat("api.beforeEmpty.layerA", light.layerShadowCullDistances[LayerA]);
        light.layerShadowCullDistances = new float[0];
        RecFloat("api.setEmpty.layerA", light.layerShadowCullDistances[LayerA]);

        // Destroyed light check.
        var tmpGo = new GameObject("DestroyedLight");
        var tmpLight = tmpGo.AddComponent<Light>();
        DestroyImmediate(tmpGo);
        string dGet, dSet;
        try { var _ = tmpLight.layerShadowCullDistances; dGet = "ok"; }
        catch (Exception e) { dGet = e.GetType().Name; }
        try { tmpLight.layerShadowCullDistances = new float[32]; dSet = "ok"; }
        catch (Exception e) { dSet = e.GetType().Name; }
        RecStr("api.destroyed.get", dGet);
        RecStr("api.destroyed.set", dSet);
    }

    void ProbeCulling()
    {
        QualitySettings.shadows = ShadowQuality.All;
        QualitySettings.shadowDistance = 50f;
        QualitySettings.shadowCascades = 1;
        QualitySettings.shadowResolution = ShadowResolution.High;
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = Color.black;
        RenderSettings.reflectionIntensity = 0f;
        RenderSettings.skybox = null;

        var standard = Shader.Find("Standard") ?? Shader.Find("Legacy Shaders/Diffuse");
        var mat = new Material(standard) { color = Color.white };
        if (mat.HasProperty("_Metallic")) mat.SetFloat("_Metallic", 0f);
        if (mat.HasProperty("_Glossiness")) mat.SetFloat("_Glossiness", 0f);
        m_Owned.Add(mat);

        // White receiver ground plane at y = 0 covering x in [-20, 20], z in [0, 40].
        var ground = GameObject.CreatePrimitive(PrimitiveType.Cube);
        ground.name = "Ground";
        ground.layer = GroundLayer;
        ground.transform.position = new Vector3(0f, -0.5f, 20f);
        ground.transform.localScale = new Vector3(40f, 1f, 40f);
        var gmr = ground.GetComponent<MeshRenderer>();
        gmr.sharedMaterial = mat;
        gmr.shadowCastingMode = ShadowCastingMode.Off;
        gmr.receiveShadows = true;
        m_Owned.Add(ground);

        // Four ShadowsOnly casters positioned directly above distinct ground sample points:
        // Camera at (0, 2, 0) looking +Z (fov=75, aspect=1):
        //   A (LayerA): center (-2, 1.5, 8), size (2, 0.5, 2)   -> planar z=8 [7..9], sph center=8.261
        //   B (LayerA): center (-4, 1.5, 18), size (3, 0.5, 3)  -> planar z=18 [16.5..19.5], sph center=18.446
        //   C (LayerB): center (+4, 1.5, 18), size (3, 0.5, 3)  -> planar z=18 [16.5..19.5], sph center=18.446
        //   D (LayerD): center (+7, 1.5, 14), size (2, 0.5, 6)  -> planar z=14 [11..17], sph center=15.660, sph center-extentsMag=12.488
        var posA = new Vector3(-2f, 0f, 8f);
        var posB = new Vector3(-4f, 0f, 18f);
        var posC = new Vector3(4f, 0f, 18f);
        var posD = new Vector3(7f, 0f, 14f);
        var goA = MakeCaster("CasterA", LayerA, new Vector3(-2f, 1.5f, 8f), new Vector3(2f, 0.5f, 2f), mat);
        var goB = MakeCaster("CasterB", LayerA, new Vector3(-4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f), mat);
        var goC = MakeCaster("CasterC", LayerB, new Vector3(4f, 1.5f, 18f), new Vector3(3f, 0.5f, 3f), mat);
        var goD = MakeCaster("CasterD", LayerD, new Vector3(7f, 1.5f, 14f), new Vector3(2f, 0.5f, 6f), mat);
        var casters = new[] { goA, goB, goC, goD };

        var camGo = new GameObject("ProbeCamera");
        m_Owned.Add(camGo);
        camGo.transform.position = new Vector3(0f, 2f, 0f);
        camGo.transform.rotation = Quaternion.identity;
        var cam = camGo.AddComponent<Camera>();
        cam.fieldOfView = 75f;
        cam.nearClipPlane = 0.5f;
        cam.farClipPlane = 100f;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.magenta;
        cam.allowHDR = false;
        cam.allowMSAA = false;
        cam.renderingPath = RenderingPath.Forward;

        const int Size = 256;
        var rt = new RenderTexture(Size, Size, 24, RenderTextureFormat.ARGB32) { antiAliasing = 1 };
        rt.Create();
        m_Owned.Add(rt);
        cam.targetTexture = rt;
        var readTex = new Texture2D(Size, Size, TextureFormat.RGBA32, false);
        m_Owned.Add(readTex);

        var dirGo = new GameObject("DirLight");
        m_Owned.Add(dirGo);
        dirGo.transform.position = new Vector3(0f, 20f, 10f);
        dirGo.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
        var dirLight = dirGo.AddComponent<Light>();
        dirLight.type = LightType.Directional;
        dirLight.color = Color.white;
        dirLight.intensity = 1f;
        dirLight.shadows = LightShadows.Hard;
        dirLight.shadowStrength = 1f;
        dirLight.shadowBias = 0f;
        dirLight.shadowNormalBias = 0f;
        dirLight.cullingMask = ~0;

        bool SampleShadowed(Vector3 worldPos)
        {
            var vp = cam.WorldToViewportPoint(worldPos);
            int px = Mathf.Clamp(Mathf.RoundToInt(vp.x * (Size - 1)), 0, Size - 1);
            int py = Mathf.Clamp(Mathf.RoundToInt(vp.y * (Size - 1)), 0, Size - 1);
            Color c = readTex.GetPixel(px, py);
            return c.r < 0.35f;
        }

        string RenderAndClassify()
        {
            cam.Render();
            var prev = RenderTexture.active;
            RenderTexture.active = rt;
            readTex.ReadPixels(new Rect(0, 0, Size, Size), 0, 0);
            readTex.Apply(false, false);
            RenderTexture.active = prev;
            return (SampleShadowed(posA) ? "A" : ".")
                 + (SampleShadowed(posB) ? "B" : ".")
                 + (SampleShadowed(posC) ? "C" : ".")
                 + (SampleShadowed(posD) ? "D" : ".");
        }

        float[] MakeMask(params (int layer, float dist)[] entries)
        {
            var arr = new float[32];
            foreach (var (l, d) in entries) arr[l] = d;
            return arr;
        }

        // Camera.TryGetCullingParameters mapping for zero, positive, negative, and NaN layerCullDistances.
        cam.layerCullDistances = MakeMask((LayerA, 12f), (LayerB, -5f), (LayerD, float.NaN));
        if (cam.TryGetCullingParameters(out var probeCullParams))
        {
            RecFloat("api.cullParam.zero", probeCullParams.GetLayerCullingDistance(0));
            RecFloat("api.cullParam.pos", probeCullParams.GetLayerCullingDistance(LayerA));
            RecFloat("api.cullParam.neg", probeCullParams.GetLayerCullingDistance(LayerB));
            RecFloat("api.cullParam.nan", probeCullParams.GetLayerCullingDistance(LayerD));
        }
        cam.layerCullDistances = new float[32];

        // --- Built-in RP regular camera visibility under Camera.layerCullDistances (spherical & negative) ---
        GraphicsSettings.defaultRenderPipeline = null;
        ground.SetActive(false);
        dirLight.enabled = false;
        RenderSettings.ambientLight = Color.white;
        cam.backgroundColor = Color.black;
        foreach (var go in casters) go.GetComponent<MeshRenderer>().shadowCastingMode = ShadowCastingMode.On;

        bool SampleLit(Vector3 worldPos)
        {
            var vp = cam.WorldToViewportPoint(worldPos);
            int px = Mathf.Clamp(Mathf.RoundToInt(vp.x * (Size - 1)), 0, Size - 1);
            int py = Mathf.Clamp(Mathf.RoundToInt(vp.y * (Size - 1)), 0, Size - 1);
            for (int dy = -1; dy <= 1; dy++)
                for (int dx = -1; dx <= 1; dx++)
                    if (readTex.GetPixel(Mathf.Clamp(px + dx, 0, Size - 1), Mathf.Clamp(py + dy, 0, Size - 1)).r > 0.5f)
                        return true;
            return false;
        }

        string RunBuiltinVis(bool spherical, float[] camDist)
        {
            cam.layerCullSpherical = spherical;
            cam.layerCullDistances = camDist ?? new float[32];
            cam.Render();
            var prev = RenderTexture.active;
            RenderTexture.active = rt;
            readTex.ReadPixels(new Rect(0, 0, Size, Size), 0, 0);
            readTex.Apply(false, false);
            RenderTexture.active = prev;
            return (SampleLit(goA.transform.position) ? "A" : ".")
                 + (SampleLit(goB.transform.position) ? "B" : ".")
                 + (SampleLit(goC.transform.position) ? "C" : ".")
                 + (SampleLit(goD.transform.position) ? "D" : ".");
        }

        RecStr("builtin.vis.default", RunBuiltinVis(false, null));
        RecStr("builtin.vis.planarAabbVsSphere", RunBuiltinVis(false, MakeMask((LayerD, 10.9f))));
        RecStr("builtin.vis.camSphericalMid", RunBuiltinVis(true, MakeMask((LayerD, 14.5f))));
        RecStr("builtin.vis.camSphericalOutsideCenter", RunBuiltinVis(true, MakeMask((LayerD, 16.5f))));
        RecStr("builtin.vis.camNegativePlanar", RunBuiltinVis(false, MakeMask((LayerA, -5f))));
        RecStr("builtin.vis.camNegativeSpherical", RunBuiltinVis(true, MakeMask((LayerA, -12f))));

        // Restore shadow-probe scene state.
        foreach (var go in casters) go.GetComponent<MeshRenderer>().shadowCastingMode = ShadowCastingMode.ShadowsOnly;
        ground.SetActive(true);
        dirLight.enabled = true;
        RenderSettings.ambientLight = Color.black;
        cam.backgroundColor = Color.magenta;

        // --- Built-in RP Directional cases ---
        void RunBuiltinDir(string name, bool spherical, float[] camDist, float[] lightDist)
        {
            cam.layerCullSpherical = spherical;
            cam.layerCullDistances = camDist ?? new float[32];
            dirLight.layerShadowCullDistances = lightDist;
            RecStr("builtin.dir." + name, RenderAndClassify());
        }

        RunBuiltinDir("default", false, null, null);
        RunBuiltinDir("lightOnly", false, null, MakeMask((LayerA, 12f)));
        RunBuiltinDir("camOnly", false, MakeMask((LayerA, 12f)), null);
        RunBuiltinDir("minCamSmaller", false, MakeMask((LayerA, 12f)), MakeMask((LayerA, 25f)));
        RunBuiltinDir("minLightSmaller", false, MakeMask((LayerA, 25f)), MakeMask((LayerA, 12f)));
        RunBuiltinDir("zeroFallback", false, MakeMask((LayerB, 12f)), MakeMask((LayerA, 12f)));
        // Caster D: planar z in [11..17], center z=14 -> 12.0 includes via extent, 10.5 culls;
        // 10.9 separates AABB extent (11.0 > 10.9 -> culled) from bounding-sphere radius (10.828 <= 10.9 -> kept).
        RunBuiltinDir("planarInsideExtent", false, null, MakeMask((LayerD, 12f)));
        RunBuiltinDir("planarAabbVsSphere", false, null, MakeMask((LayerD, 10.9f)));
        RunBuiltinDir("planarOutsideExtent", false, null, MakeMask((LayerD, 10.5f)));
        // Caster D: spherical center dist = 15.660, center - extents.magnitude = 12.488.
        // 14.5 is between 12.488 and 15.660 -> distinguishes center-only vs sphere-radius test!
        RunBuiltinDir("sphericalMid", true, null, MakeMask((LayerD, 14.5f)));
        RunBuiltinDir("sphericalOutsideCenter", true, null, MakeMask((LayerD, 16.5f)));
        // Camera.layerCullDistances with spherical=true and negative values (lightDist=null).
        RunBuiltinDir("camSphericalMid", true, MakeMask((LayerD, 14.5f)), null);
        RunBuiltinDir("camSphericalOutsideCenter", true, MakeMask((LayerD, 16.5f)), null);
        RunBuiltinDir("camNegativePlanar", false, MakeMask((LayerA, -5f)), null);
        RunBuiltinDir("camNegativeSpherical", true, MakeMask((LayerA, -12f)), null);
        // Mixed-sign spherical & NaN controls.
        RunBuiltinDir("mixedSignSpherical", true, MakeMask((LayerD, 12f)), MakeMask((LayerD, -20f)));
        RunBuiltinDir("nanLightDist", false, MakeMask((LayerA, 12f)), MakeMask((LayerA, float.NaN)));
        RunBuiltinDir("nanCamDist", false, MakeMask((LayerA, float.NaN)), MakeMask((LayerA, 12f)));
        // Negative distances (planar & spherical) on Light.layerShadowCullDistances.
        RunBuiltinDir("negativePlanar", false, null, MakeMask((LayerA, -5f)));
        RunBuiltinDir("negativeSpherical", true, null, MakeMask((LayerA, -12f)));
        // Clear via null restores all shadows.
        RunBuiltinDir("afterClearNull", false, null, null);
        // 4-cascade control with lightOnly.
        QualitySettings.shadowCascades = 4;
        RunBuiltinDir("cascade4LightOnly", false, null, MakeMask((LayerA, 12f)));
        QualitySettings.shadowCascades = 1;

        // Built-in RP Graphics.DrawMesh shadow caster controls.
        var cubeMesh = goA.GetComponent<MeshFilter>().sharedMesh;
        foreach (var go in casters) go.SetActive(false);

        void RunBuiltinDrawMesh(string name, float[] camDist, float[] lightDist)
        {
            cam.layerCullSpherical = false;
            cam.layerCullDistances = camDist ?? new float[32];
            dirLight.layerShadowCullDistances = lightDist;
            Graphics.DrawMesh(cubeMesh, Matrix4x4.TRS(new Vector3(-2f, 1.5f, 8f), Quaternion.identity, new Vector3(2f, 0.5f, 2f)), mat, LayerA, cam, 0, null, ShadowCastingMode.ShadowsOnly, false);
            Graphics.DrawMesh(cubeMesh, Matrix4x4.TRS(new Vector3(-4f, 1.5f, 18f), Quaternion.identity, new Vector3(3f, 0.5f, 3f)), mat, LayerA, cam, 0, null, ShadowCastingMode.ShadowsOnly, false);
            RecStr("builtin.drawMesh." + name, RenderAndClassify());
        }

        RunBuiltinDrawMesh("default", null, null);
        RunBuiltinDrawMesh("lightOnly", null, MakeMask((LayerA, 12f)));
        RunBuiltinDrawMesh("camOnly", MakeMask((LayerA, 12f)), null);
        foreach (var go in casters) go.SetActive(true);

        // --- Built-in RP Spot & Point controls ---
        dirLight.enabled = false;

        var spotGo = new GameObject("SpotLight");
        m_Owned.Add(spotGo);
        spotGo.transform.position = new Vector3(-2f, 5f, 8f);
        spotGo.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
        var spotLight = spotGo.AddComponent<Light>();
        spotLight.type = LightType.Spot;
        spotLight.range = 15f;
        spotLight.spotAngle = 80f;
        spotLight.intensity = 4f;
        spotLight.shadows = LightShadows.Hard;
        spotLight.shadowStrength = 1f;
        spotLight.shadowBias = 0f;
        spotLight.shadowNormalBias = 0f;

        cam.layerCullSpherical = false;
        cam.layerCullDistances = new float[32];
        spotLight.layerShadowCullDistances = null;
        RecBool("builtin.spot.default", RenderAndClassify()[0] == 'A');
        spotLight.layerShadowCullDistances = MakeMask((LayerA, 1f));
        RecBool("builtin.spot.lightDistIgnored", RenderAndClassify()[0] == 'A');
        cam.layerCullDistances = MakeMask((LayerA, 1f));
        RecBool("builtin.spot.camDistApplied", RenderAndClassify()[0] == 'A');
        spotLight.enabled = false;

        var pointGo = new GameObject("PointLight");
        m_Owned.Add(pointGo);
        pointGo.transform.position = new Vector3(-2f, 5f, 8f);
        var pointLight = pointGo.AddComponent<Light>();
        pointLight.type = LightType.Point;
        pointLight.range = 15f;
        pointLight.intensity = 4f;
        pointLight.shadows = LightShadows.Hard;
        pointLight.shadowStrength = 1f;
        pointLight.shadowBias = 0f;
        pointLight.shadowNormalBias = 0f;

        cam.layerCullDistances = new float[32];
        pointLight.layerShadowCullDistances = null;
        RecBool("builtin.point.default", RenderAndClassify()[0] == 'A');
        pointLight.layerShadowCullDistances = MakeMask((LayerA, 1f));
        RecBool("builtin.point.lightDistIgnored", RenderAndClassify()[0] == 'A');
        cam.layerCullDistances = MakeMask((LayerA, 1f));
        RecBool("builtin.point.camDistApplied", RenderAndClassify()[0] == 'A');
        pointLight.enabled = false;

        // --- Custom SRP: GetShadowCasterBounds + DrawShadows ---
        var srp = ScriptableObject.CreateInstance<ShadowCullSrpAsset>();
        m_Owned.Add(srp);
        GraphicsSettings.defaultRenderPipeline = srp;
        ShadowCullSrpAsset.ShadowDistance = 50f;

        // Dedicated color RT for custom SRP DrawShadows visibility verification via shadow depth.
        // We check GetShadowCasterBounds directly AND count whether DrawShadows renders casters by
        // reading back a 128x128 shadow map rendered with a replacement depth-to-color or standard
        // ShadowCaster pass (via RenderTexture depth -> Blit or GetShadowCasterBounds).
        // First, measure CullingResults.GetShadowCasterBounds across every Directional/Spot/Point case!
        void RunSrpCase(string key, Light targetLight, bool spherical, float[] camDist, float[] lightDist,
            ShadowCullSrpAsset.ParamsCallback onParams = null, Action postCull = null)
        {
            dirLight.enabled = targetLight == dirLight;
            spotLight.enabled = targetLight == spotLight;
            pointLight.enabled = targetLight == pointLight;
            cam.layerCullSpherical = spherical;
            cam.layerCullDistances = camDist ?? new float[32];
            targetLight.layerShadowCullDistances = lightDist;

            bool got = false;
            Bounds bounds = default;
            int foundIndex = -1;
            ShadowCullSrpAsset.OnParams = onParams;
            ShadowCullSrpAsset.OnCull = (ctx, c, cr) =>
            {
                postCull?.Invoke();
                for (int i = 0; i < cr.visibleLights.Length; i++)
                {
                    if (cr.visibleLights[i].light == targetLight)
                    {
                        foundIndex = i;
                        got = cr.GetShadowCasterBounds(i, out bounds);
                        break;
                    }
                }
            };
            cam.Render();
            ShadowCullSrpAsset.OnParams = null;
            ShadowCullSrpAsset.OnCull = null;
            if (foundIndex < 0) RecStr("srp." + key, "notVisible");
            else RecBounds("srp." + key, got, bounds);
        }

        // Directional SRP GetShadowCasterBounds cases:
        RunSrpCase("dir.default", dirLight, false, null, null);
        RunSrpCase("dir.lightOnly", dirLight, false, null, MakeMask((LayerA, 12f)));
        RunSrpCase("dir.camOnly", dirLight, false, MakeMask((LayerA, 12f)), null);
        RunSrpCase("dir.minCamSmaller", dirLight, false, MakeMask((LayerA, 12f)), MakeMask((LayerA, 25f)));
        RunSrpCase("dir.minLightSmaller", dirLight, false, MakeMask((LayerA, 25f)), MakeMask((LayerA, 12f)));
        RunSrpCase("dir.zeroFallback", dirLight, false, MakeMask((LayerB, 12f)), MakeMask((LayerA, 12f)));
        RunSrpCase("dir.planarInsideExtent", dirLight, false, null, MakeMask((LayerD, 12f)));
        RunSrpCase("dir.planarAabbVsSphere", dirLight, false, null, MakeMask((LayerD, 10.9f)));
        RunSrpCase("dir.planarOutsideExtent", dirLight, false, null, MakeMask((LayerD, 10.5f)));
        RunSrpCase("dir.sphericalMid", dirLight, true, null, MakeMask((LayerD, 14.5f)));
        RunSrpCase("dir.sphericalOutsideCenter", dirLight, true, null, MakeMask((LayerD, 16.5f)));
        RunSrpCase("dir.camSphericalMid", dirLight, true, MakeMask((LayerD, 14.5f)), null);
        RunSrpCase("dir.camSphericalOutsideCenter", dirLight, true, MakeMask((LayerD, 16.5f)), null);
        RunSrpCase("dir.camNegativePlanar", dirLight, false, MakeMask((LayerA, -5f)), null);
        RunSrpCase("dir.camNegativeSpherical", dirLight, true, MakeMask((LayerA, -12f)), null);
        RunSrpCase("dir.mixedSignSpherical", dirLight, true, MakeMask((LayerD, 12f)), MakeMask((LayerD, -20f)));
        RunSrpCase("dir.nanLightDist", dirLight, false, MakeMask((LayerA, 12f)), MakeMask((LayerA, float.NaN)));
        RunSrpCase("dir.nanCamDist", dirLight, false, MakeMask((LayerA, float.NaN)), MakeMask((LayerA, 12f)));
        RunSrpCase("dir.negativePlanar", dirLight, false, null, MakeMask((LayerA, -5f)));
        RunSrpCase("dir.negativeSpherical", dirLight, true, null, MakeMask((LayerA, -12f)));
        // ScriptableCullingParameters.SetLayerCullingDistance override & post-Cull mutation controls.
        RunSrpCase("dir.paramOverride", dirLight, false, null, null,
            onParams: (ref ScriptableCullingParameters p) => p.SetLayerCullingDistance(LayerA, 12f));
        RunSrpCase("dir.postCullMutate", dirLight, false, MakeMask((LayerA, 12f)), null,
            postCull: () => cam.layerCullDistances = new float[32]);
        // Cull all layers via light.layerShadowCullDistances -> GetShadowCasterBounds should return false!
        RunSrpCase("dir.cullAll", dirLight, false, null, MakeMask((LayerA, 1f), (LayerB, 1f), (LayerD, 1f)));

        // Spot & Point SRP GetShadowCasterBounds controls:
        RunSrpCase("spot.default", spotLight, false, null, null);
        RunSrpCase("spot.lightDistIgnored", spotLight, false, null, MakeMask((LayerA, 1f)));
        RunSrpCase("spot.camDistApplied", spotLight, false, MakeMask((LayerA, 1f)), null);
        RunSrpCase("point.default", pointLight, false, null, null);
        RunSrpCase("point.lightDistIgnored", pointLight, false, null, MakeMask((LayerA, 1f)));
        RunSrpCase("point.camDistApplied", pointLight, false, MakeMask((LayerA, 1f)), null);

        // Custom SRP DrawShadows rendered-caster check:
        var srpShader = Shader.Find("Hidden/ShadowProbeColor");
        var srpMat = new Material(srpShader);
        m_Owned.Add(srpMat);
        foreach (var go in casters) go.GetComponent<MeshRenderer>().sharedMaterial = srpMat;

        var srpRt = new RenderTexture(128, 128, 24, RenderTextureFormat.ARGB32) { antiAliasing = 1 };
        srpRt.Create();
        m_Owned.Add(srpRt);
        var srpRead = new Texture2D(128, 128, TextureFormat.RGBA32, false);
        m_Owned.Add(srpRead);

        void RunSrpDrawDir(string key, bool spherical, float[] camDist, float[] lightDist,
            ShadowCullSrpAsset.ParamsCallback onParams = null, Action postCull = null, Action beforeRender = null)
        {
            dirLight.enabled = true;
            spotLight.enabled = false;
            pointLight.enabled = false;
            cam.layerCullSpherical = spherical;
            cam.layerCullDistances = camDist ?? new float[32];
            dirLight.layerShadowCullDistances = lightDist;

            Matrix4x4 usedView = Matrix4x4.identity, usedProj = Matrix4x4.identity;
            bool drew = false;
            ShadowCullSrpAsset.OnParams = onParams;
            ShadowCullSrpAsset.OnCull = (ctx, c, cr) =>
            {
                postCull?.Invoke();
                for (int i = 0; i < cr.visibleLights.Length; i++)
                {
                    if (cr.visibleLights[i].light != dirLight) continue;
                    if (!cr.ComputeDirectionalShadowMatricesAndCullingPrimitives(i, 0, 1, new Vector3(1f, 0f, 0f), 128, 0.2f, out usedView, out usedProj, out var splitData))
                        break;
                    var splits = new Unity.Collections.NativeArray<ShadowSplitData>(1, Unity.Collections.Allocator.Temp);
                    splits[0] = splitData;
                    var perLight = new Unity.Collections.NativeArray<LightShadowCasterCullingInfo>(cr.visibleLights.Length, Unity.Collections.Allocator.Temp);
                    perLight[i] = new LightShadowCasterCullingInfo
                    {
                        splitRange = new RangeInt(0, 1),
                        projectionType = BatchCullingProjectionType.Orthographic,
                    };
                    var cullingInfos = new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = perLight };
                    ctx.CullShadowCasters(cr, cullingInfos);
                    var sds = new ShadowDrawingSettings(cr, i) { useRenderingLayerMaskTest = false };
                    var rl = ctx.CreateShadowRendererList(ref sds);
                    var cmd = new CommandBuffer { name = "SrpShadowProbe" };
                    cmd.SetRenderTarget(srpRt);
                    cmd.ClearRenderTarget(true, true, Color.black);
                    cmd.SetViewProjectionMatrices(usedView, usedProj);
                    cmd.DrawRendererList(rl);
                    ctx.ExecuteCommandBuffer(cmd);
                    cmd.Dispose();
                    splits.Dispose();
                    perLight.Dispose();
                    drew = true;
                    break;
                }
            };
            beforeRender?.Invoke();
            cam.Render();
            ShadowCullSrpAsset.OnParams = null;
            ShadowCullSrpAsset.OnCull = null;

            if (!drew) { RecStr(key, "none"); return; }
            var prev = RenderTexture.active;
            RenderTexture.active = srpRt;
            srpRead.ReadPixels(new Rect(0, 0, 128, 128), 0, 0);
            srpRead.Apply(false, false);
            RenderTexture.active = prev;

            var vpMat = usedProj * usedView;
            string hit = "";
            var labels = new[] { "A", "B", "C", "D" };
            for (int k = 0; k < casters.Length; k++)
            {
                var p = casters[k].transform.position;
                Vector4 clip = vpMat * new Vector4(p.x, p.y, p.z, 1f);
                float ndcX = clip.x / clip.w;
                float ndcY = clip.y / clip.w;
                int px = Mathf.Clamp(Mathf.RoundToInt((ndcX * 0.5f + 0.5f) * 127f), 0, 127);
                int py = Mathf.Clamp(Mathf.RoundToInt((ndcY * 0.5f + 0.5f) * 127f), 0, 127);
                // Sample a 3x3 neighborhood around projected center to avoid single-texel edge sensitivity.
                bool red = false;
                for (int dy = -1; dy <= 1 && !red; dy++)
                    for (int dx = -1; dx <= 1 && !red; dx++)
                        if (srpRead.GetPixel(Mathf.Clamp(px + dx, 0, 127), Mathf.Clamp(py + dy, 0, 127)).r > 0.5f)
                            red = true;
                hit += red ? labels[k] : ".";
            }
            RecStr(key, hit);
        }

        RunSrpDrawDir("srp.draw.default", false, null, null);
        RunSrpDrawDir("srp.draw.lightOnly", false, null, MakeMask((LayerA, 12f)));
        RunSrpDrawDir("srp.draw.minCamSmaller", false, MakeMask((LayerA, 12f)), MakeMask((LayerA, 25f)));
        RunSrpDrawDir("srp.draw.planarInsideExtent", false, null, MakeMask((LayerD, 12f)));
        RunSrpDrawDir("srp.draw.planarAabbVsSphere", false, null, MakeMask((LayerD, 10.9f)));
        RunSrpDrawDir("srp.draw.planarOutsideExtent", false, null, MakeMask((LayerD, 10.5f)));
        RunSrpDrawDir("srp.draw.sphericalMid", true, null, MakeMask((LayerD, 14.5f)));
        RunSrpDrawDir("srp.draw.sphericalOutsideCenter", true, null, MakeMask((LayerD, 16.5f)));
        RunSrpDrawDir("srp.draw.camSphericalMid", true, MakeMask((LayerD, 14.5f)), null);
        RunSrpDrawDir("srp.draw.camSphericalOutsideCenter", true, MakeMask((LayerD, 16.5f)), null);
        RunSrpDrawDir("srp.draw.paramOverride", false, null, null,
            onParams: (ref ScriptableCullingParameters p) => p.SetLayerCullingDistance(LayerA, 12f));
        RunSrpDrawDir("srp.draw.postCullMutate", false, MakeMask((LayerA, 12f)), null,
            postCull: () => cam.layerCullDistances = new float[32]);

        // SRP Graphics.DrawMesh shadow caster controls.
        foreach (var go in casters) go.SetActive(false);
        Action queueSrpDrawMesh = () =>
        {
            Graphics.DrawMesh(cubeMesh, Matrix4x4.TRS(new Vector3(-2f, 1.5f, 8f), Quaternion.identity, new Vector3(2f, 0.5f, 2f)), srpMat, LayerA, cam, 0, null, ShadowCastingMode.ShadowsOnly, false);
            Graphics.DrawMesh(cubeMesh, Matrix4x4.TRS(new Vector3(-4f, 1.5f, 18f), Quaternion.identity, new Vector3(3f, 0.5f, 3f)), srpMat, LayerA, cam, 0, null, ShadowCastingMode.ShadowsOnly, false);
        };
        RunSrpDrawDir("srp.drawMesh.default", false, null, null, beforeRender: queueSrpDrawMesh);
        RunSrpDrawDir("srp.drawMesh.lightOnly", false, null, MakeMask((LayerA, 12f)), beforeRender: queueSrpDrawMesh);
        RunSrpDrawDir("srp.drawMesh.camOnly", false, MakeMask((LayerA, 12f)), null, beforeRender: queueSrpDrawMesh);
        foreach (var go in casters) go.SetActive(true);
    }
}
