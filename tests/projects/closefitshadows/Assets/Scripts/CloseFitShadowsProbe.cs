using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Built-in RP directional shadow parity probe for <see cref="ShadowProjection.CloseFit"/>
/// versus <see cref="ShadowProjection.StableFit"/> controls: narrow-FOV sharp vs blocky
/// shadow resolution, multi-cascade linear splits (including empty near cascade), and
/// opaque receiver bounding controls.
/// Captures PNGs and <c>events.txt</c> into <c>CLOSEFITSHADOWS_PROBE_OUT</c> and exits.
/// </summary>
public class CloseFitShadowsProbe : MonoBehaviour
{
    const int Width = 240, Height = 240;
    readonly List<GameObject> m_Case = new List<GameObject>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject("CloseFitShadowsProbe").AddComponent<CloseFitShadowsProbe>();

    GameObject Add(GameObject go)
    {
        m_Case.Add(go);
        return go;
    }

    (Renderer Board, Renderer Rod) StageNarrow(Material mat)
    {
        var board = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        board.transform.position = Vector3.zero;
        board.transform.localScale = new Vector3(2.2f, 0.1f, 2.2f);
        var boardRenderer = board.GetComponent<Renderer>();
        boardRenderer.sharedMaterial = mat;

        // Thin elevated rod whose shadow stays sharp under CloseFit but collapses into
        // coarse texels under StableFit when FOV is narrow and shadowDistance is large.
        var rod = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        rod.transform.position = new Vector3(-0.25f, 0.35f, 0.0f);
        rod.transform.rotation = Quaternion.Euler(0f, 18f, 0f);
        rod.transform.localScale = new Vector3(0.08f, 0.08f, 1.4f);
        var rodRenderer = rod.GetComponent<Renderer>();
        rodRenderer.sharedMaterial = mat;

        return (boardRenderer, rodRenderer);
    }

    void StageWideCascades(Material mat)
    {
        var nearBoard = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        nearBoard.transform.position = new Vector3(0f, 0f, 0f);
        nearBoard.transform.localScale = new Vector3(20f, 0.1f, 20f);
        nearBoard.GetComponent<Renderer>().sharedMaterial = mat;

        var nearPillar = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        nearPillar.transform.position = new Vector3(-1.5f, 0.9f, -1.5f);
        nearPillar.transform.localScale = new Vector3(0.5f, 1.8f, 0.5f);
        nearPillar.GetComponent<Renderer>().sharedMaterial = mat;

        var farPillar = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
        farPillar.transform.position = new Vector3(2.2f, 1.2f, 3.5f);
        farPillar.transform.localScale = new Vector3(0.7f, 2.4f, 0.7f);
        farPillar.GetComponent<Renderer>().sharedMaterial = mat;
    }

    Light Directional(Vector3 euler, LightShadows shadows, float strength = 0.8f)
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
        l.shadowResolution = LightShadowResolution.Medium;
        return l;
    }

    void Capture(string dir, string name, Vector3 camPos, Vector3 lookAt, float fov, float farClip = 1000f)
    {
        var go = Add(new GameObject("camera"));
        go.transform.position = camPos;
        go.transform.LookAt(lookAt);
        var camera = go.AddComponent<Camera>();
        camera.fieldOfView = fov;
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = farClip;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = new Color(0.06f, 0.07f, 0.1f);
        var target = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32);
        camera.targetTexture = target;
        camera.Render();
        if (!string.IsNullOrEmpty(name))
        {
            RenderTexture.active = target;
            var texture = new Texture2D(Width, Height, TextureFormat.RGBA32, false);
            texture.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
            texture.Apply();
            RenderTexture.active = null;
            File.WriteAllBytes(Path.Combine(dir, name + ".png"), texture.EncodeToPNG());
            DestroyImmediate(texture);
        }
        camera.targetTexture = null;
        DestroyImmediate(target);
        foreach (var o in m_Case) DestroyImmediate(o);
        m_Case.Clear();
    }

    void Start()
    {
        string dir = Environment.GetEnvironmentVariable("CLOSEFITSHADOWS_PROBE_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);

        var errors = new List<string>();
        Application.LogCallback onLog = (msg, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception) errors.Add(msg);
        };
        Application.logMessageReceived += onLog;

        Material opaque = null;
        Material transparent = null;
        try
        {
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.ambientLight = new Color(0.12f, 0.12f, 0.14f);
            RenderSettings.reflectionIntensity = 0f;
            QualitySettings.shadows = ShadowQuality.All;
            QualitySettings.shadowResolution = ShadowResolution.Medium;
            QualitySettings.shadowNearPlaneOffset = 3f;

            opaque = new Material(Shader.Find("Standard")) { color = new Color(0.82f, 0.82f, 0.82f, 1f) };
            opaque.SetFloat("_Glossiness", 0.1f);
            transparent = new Material(Shader.Find("Standard")) { color = new Color(0.8f, 0.2f, 0.2f, 0.2f) };
            transparent.renderQueue = 3000;

            var sb = new StringBuilder();
            var narrowPos = new Vector3(0f, 15f, -3f);
            var sunEuler = new Vector3(50f, -30f, 0f);

            // 1. Narrow FOV (10 deg) + large shadowDistance (100) + CloseFit Hard: sharp rod shadow.
            QualitySettings.shadowProjection = ShadowProjection.CloseFit;
            QualitySettings.shadowCascades = 1;
            QualitySettings.shadowDistance = 100f;
            StageNarrow(opaque);
            Directional(sunEuler, LightShadows.Hard);
            Capture(dir, "narrow_close_hard", narrowPos, Vector3.zero, 10f);

            // 2. Narrow FOV + CloseFit Soft (3.65x screen-space soft normalBias + PCF).
            StageNarrow(opaque);
            Directional(sunEuler, LightShadows.Soft);
            Capture(dir, "narrow_close_soft", narrowPos, Vector3.zero, 10f);

            // 3. Control: exact same narrow FOV scene under StableFit (shadow collapses into coarse texels).
            QualitySettings.shadowProjection = ShadowProjection.StableFit;
            StageNarrow(opaque);
            Directional(sunEuler, LightShadows.Hard);
            Capture(dir, "control_narrow_stable_hard", narrowPos, Vector3.zero, 10f);

            // 4. Multi-cascade CloseFit (2 cascades, camera far enough that cascade 0 is empty).
            QualitySettings.shadowProjection = ShadowProjection.CloseFit;
            QualitySettings.shadowCascades = 2;
            QualitySettings.shadowCascade2Split = 0.33333334f;
            QualitySettings.shadowDistance = 30f;
            StageWideCascades(opaque);
            Directional(sunEuler, LightShadows.Hard);
            Capture(dir, "wide_close_cascades2", new Vector3(0f, 15f, -3f), Vector3.zero, 45f);

            // 5. Multi-cascade CloseFit (4 cascades, Soft) with near and far pillars across cascades.
            QualitySettings.shadowCascades = 4;
            QualitySettings.shadowCascade4Split = new Vector3(0.06666667f, 0.2f, 0.46666667f);
            StageWideCascades(opaque);
            Directional(sunEuler, LightShadows.Soft);
            Capture(dir, "wide_close_cascades4", new Vector3(0f, 6f, -9f), new Vector3(0f, 0f, 1f), 45f);

            // 6. Control: extra transparent (queue 3000), non-receiving, and offscreen meshes must NOT
            //    widen the CloseFit receiver bounds.
            QualitySettings.shadowCascades = 1;
            QualitySettings.shadowDistance = 100f;
            StageNarrow(opaque);
            var nonReceiver = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
            nonReceiver.transform.position = new Vector3(1.1f, 0f, 0f);
            nonReceiver.transform.localScale = new Vector3(1.5f, 0.1f, 1.5f);
            var nonRecvR = nonReceiver.GetComponent<Renderer>();
            nonRecvR.sharedMaterial = opaque;
            nonRecvR.receiveShadows = false;
            nonRecvR.shadowCastingMode = ShadowCastingMode.Off;

            var transpObj = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
            transpObj.transform.position = new Vector3(-1.1f, 0.02f, 0f);
            transpObj.transform.localScale = new Vector3(1.5f, 0.05f, 1.5f);
            var transpR = transpObj.GetComponent<Renderer>();
            transpR.sharedMaterial = transparent;
            transpR.shadowCastingMode = ShadowCastingMode.Off;

            var offscreen = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
            offscreen.transform.position = new Vector3(50f, 0f, 0f);
            offscreen.transform.localScale = new Vector3(10f, 0.1f, 10f);
            offscreen.GetComponent<Renderer>().sharedMaterial = opaque;

            Directional(sunEuler, LightShadows.Hard);
            Capture(dir, "control_receiver_bounds", narrowPos, Vector3.zero, 10f);

            // 7. Control: zero opaque receivers under CloseFit skips shadows cleanly.
            var (boardOff, rodOff) = StageNarrow(opaque);
            boardOff.receiveShadows = false;
            rodOff.receiveShadows = false;
            Directional(sunEuler, LightShadows.Hard);
            Capture(dir, "control_no_receivers", narrowPos, Vector3.zero, 10f);

            // 8-9. Shadow fade band control: a receiver strip spanning [z=6..24] at shadowDistance=25
            //      crosses the [0.6*d, d] radial StableFit fade vs [0.75*d, d] linear-Z CloseFit fade.
            QualitySettings.shadowCascades = 1;
            QualitySettings.shadowDistance = 25f;
            void StageFadeBand()
            {
                var strip = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
                strip.transform.position = new Vector3(0f, 0f, 15f);
                strip.transform.localScale = new Vector3(8f, 0.1f, 20f);
                strip.GetComponent<Renderer>().sharedMaterial = opaque;

                var bar = Add(GameObject.CreatePrimitive(PrimitiveType.Cube));
                bar.transform.position = new Vector3(-0.6f, 0.9f, 15f);
                bar.transform.localScale = new Vector3(0.4f, 0.4f, 20f);
                bar.GetComponent<Renderer>().sharedMaterial = opaque;
            }
            QualitySettings.shadowProjection = ShadowProjection.CloseFit;
            StageFadeBand();
            Directional(new Vector3(55f, 90f, 0f), LightShadows.Hard);
            Capture(dir, "fade_close_band", new Vector3(0f, 3.5f, 0f), new Vector3(0f, 0f, 16f), 45f);

            QualitySettings.shadowProjection = ShadowProjection.StableFit;
            StageFadeBand();
            Directional(new Vector3(55f, 90f, 0f), LightShadows.Hard);
            Capture(dir, "control_fade_stable_band", new Vector3(0f, 3.5f, 0f), new Vector3(0f, 0f, 16f), 45f);

            sb.Append("error_count=").Append(errors.Count).Append('\n');
            File.WriteAllText(Path.Combine(dir, "events.txt"), sb.ToString());
        }
        finally
        {
            Application.logMessageReceived -= onLog;
            if (opaque != null) DestroyImmediate(opaque);
            if (transparent != null) DestroyImmediate(transparent);
        }

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
