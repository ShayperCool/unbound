using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Jobs;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using Object = UnityEngine.Object;

[InitializeOnLoad]
public static class ScaledLightMatrixProbe
{
    const string Variable = "SCALED_LIGHT_MATRIX_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<object> s_Steps;

    static ScaledLightMatrixProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state != PlayModeStateChange.EnteredPlayMode) return;
            Application.logMessageReceived += (message, stack, type) =>
            {
                if (type == LogType.Warning || type == LogType.Error || type == LogType.Exception)
                    s_Logs.Add(type + ": " + message.Split('\n')[0]);
            };
            EditorApplication.delayCall += () =>
            {
                s_Steps = Steps();
                EditorApplication.update += Tick;
            };
        };
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Main.unity");
        EditorApplication.EnterPlaymode();
    }

    static void Tick()
    {
        bool more;
        try { more = s_Steps.MoveNext(); }
        catch (Exception e) { Put("run.threw", e.GetType().FullName + ": " + e.Message.Split('\n')[0]); more = false; }
        if (more) return;
        EditorApplication.update -= Tick;
        Put("logs", string.Join(" | ", s_Logs));
        Put("complete", true);
        File.WriteAllText(Path.Combine(Environment.GetEnvironmentVariable(Variable), "values.jsonl"), s_Out.ToString());
        EditorApplication.Exit(0);
    }

    static int[] EncodeMatrix(Matrix4x4 m)
    {
        return new[]
        {
            Mathf.RoundToInt(m.m00 * 10000f), Mathf.RoundToInt(m.m10 * 10000f), Mathf.RoundToInt(m.m20 * 10000f), Mathf.RoundToInt(m.m30 * 10000f),
            Mathf.RoundToInt(m.m01 * 10000f), Mathf.RoundToInt(m.m11 * 10000f), Mathf.RoundToInt(m.m21 * 10000f), Mathf.RoundToInt(m.m31 * 10000f),
            Mathf.RoundToInt(m.m02 * 10000f), Mathf.RoundToInt(m.m12 * 10000f), Mathf.RoundToInt(m.m22 * 10000f), Mathf.RoundToInt(m.m32 * 10000f),
            Mathf.RoundToInt(m.m03 * 10000f), Mathf.RoundToInt(m.m13 * 10000f), Mathf.RoundToInt(m.m23 * 10000f), Mathf.RoundToInt(m.m33 * 10000f),
        };
    }

    static int[] ReadRgb(Texture2D read, int x, int y)
    {
        Color32 c = read.GetPixel(x, y);
        return new[] { (int)c.r, (int)c.g, (int)c.b };
    }

    static IEnumerator<object> Steps()
    {
        ShaderUtil.allowAsyncCompilation = false;
        var made = new List<GameObject>();
        var materials = new List<Material>();
        var asset = (UniversalRenderPipelineAsset)GraphicsSettings.currentRenderPipeline;
        var flags = BindingFlags.NonPublic | BindingFlags.Instance;
        var rendererData = (UniversalRendererData)((ScriptableRendererData[])typeof(UniversalRenderPipelineAsset)
            .GetField("m_RendererDataList", flags).GetValue(asset))[0];

        // Clear any existing scene lights so only our probe lights participate.
        foreach (var existing in Object.FindObjectsByType<Light>(FindObjectsInactive.Include, FindObjectsSortMode.None))
            existing.enabled = false;

        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = Color.black;
        RenderSettings.skybox = null;
        RenderSettings.reflectionIntensity = 0f;

        var camGo = new GameObject("ProbeCamera");
        made.Add(camGo);
        var cam = camGo.AddComponent<Camera>();
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        cam.fieldOfView = 60f;
        cam.nearClipPlane = 0.1f;
        cam.farClipPlane = 50f;
        camGo.transform.SetPositionAndRotation(new Vector3(0f, 5f, 0f), Quaternion.Euler(90f, 0f, 0f));

        // White matte URP Lit floor quad at y = 0.
        var floor = GameObject.CreatePrimitive(PrimitiveType.Quad);
        made.Add(floor);
        Object.DestroyImmediate(floor.GetComponent<Collider>());
        floor.transform.SetPositionAndRotation(Vector3.zero, Quaternion.Euler(90f, 0f, 0f));
        floor.transform.localScale = new Vector3(12f, 12f, 1f);
        var floorMat = new Material(Shader.Find("Universal Render Pipeline/Lit"));
        materials.Add(floorMat);
        floorMat.SetColor("_BaseColor", Color.white);
        floorMat.SetFloat("_Metallic", 0f);
        floorMat.SetFloat("_Smoothness", 0f);
        floor.GetComponent<MeshRenderer>().sharedMaterial = floorMat;

        // 1. Visual rendering parity under both URP Forward and URP Deferred (StencilDeferred on Vulkan).
        // All 5 spot light setups share the exact same world position (0, 2, 0) and world rotation (90, 0, 0),
        // differing only in transform scale hierarchy.
        var modes = new[] { (RenderingMode.Forward, "forward"), (RenderingMode.Deferred, "deferred") };
        var renderCases = new (string name, Quaternion parentRot, Vector3 parentScale, Vector3 childScale)[]
        {
            ("unscaled", Quaternion.identity, Vector3.one, Vector3.one),
            ("scaled_down", Quaternion.identity, new Vector3(0.47f, 0.47f, 0.47f), Vector3.one),
            ("scaled_up", Quaternion.identity, new Vector3(2.5f, 2.5f, 2.5f), Vector3.one),
            ("sheared", Quaternion.Euler(35f, 20f, 15f), new Vector3(0.5f, 2f, 0.5f), new Vector3(1.5f, 0.8f, 2f)),
            ("neg_parent", Quaternion.identity, new Vector3(-1f, 1f, 1f), Vector3.one),
        };

        var worldPos = new Vector3(0f, 2f, 0f);
        var worldRot = Quaternion.Euler(90f, 0f, 0f);

        foreach (var (mode, modeName) in modes)
        {
            rendererData.renderingMode = mode;
            rendererData.SetDirty();
            yield return null;

            var renderer = asset.GetRenderer(0);
            var actualMode = renderer.GetType().GetProperty("renderingModeActual", flags).GetValue(renderer);
            Put("render." + modeName + ".actual_mode", actualMode.ToString());

            // Warm up this mode's shader variants before recording.
            var warmGo = new GameObject("Warmup_" + modeName);
            warmGo.transform.SetPositionAndRotation(worldPos, worldRot);
            var warmLight = warmGo.AddComponent<Light>();
            warmLight.type = LightType.Spot;
            warmLight.color = new Color(1f, 0.55f, 0f);
            warmLight.intensity = 4f;
            warmLight.range = 5.22f;
            warmLight.spotAngle = 95.5f;
            warmLight.shadows = LightShadows.None;
            var warmRt = new RenderTexture(128, 128, 24, RenderTextureFormat.ARGB32) { name = "WarmupRT" };
            var warmRead = new Texture2D(1, 1, TextureFormat.RGBA32, false);
            cam.targetTexture = warmRt;
            for (int w = 0; w < 300; w++)
            {
                cam.Render();
                var prevWarm = RenderTexture.active;
                RenderTexture.active = warmRt;
                warmRead.ReadPixels(new Rect(64, 64, 1, 1), 0, 0);
                warmRead.Apply(false, false);
                RenderTexture.active = prevWarm;
                if (warmRead.GetPixel(0, 0).r > 0.1f) break;
                yield return null;
            }
            cam.targetTexture = null;
            Object.DestroyImmediate(warmRead);
            warmRt.Release();
            Object.DestroyImmediate(warmRt);
            Object.DestroyImmediate(warmGo);

            foreach (var (caseName, parentRot, parentScale, childScale) in renderCases)
            {
                var parent = new GameObject("RenderP_" + modeName + "_" + caseName);
                parent.transform.SetPositionAndRotation(new Vector3(0f, 1f, 0f), parentRot);
                parent.transform.localScale = parentScale;
                var child = new GameObject("RenderL_" + modeName + "_" + caseName);
                child.transform.SetParent(parent.transform, false);
                child.transform.localScale = childScale;
                child.transform.SetPositionAndRotation(worldPos, worldRot);
                var light = child.AddComponent<Light>();
                light.type = LightType.Spot;
                light.color = new Color(1f, 0.55f, 0f);
                light.intensity = 4f;
                light.range = 5.22f;
                light.spotAngle = 95.5f;
                light.shadows = LightShadows.None;

                yield return null;
                var target = new RenderTexture(128, 128, 24, RenderTextureFormat.ARGB32) { name = "ScaledLightRT" };
                cam.targetTexture = target;
                cam.Render();
                cam.Render();
                var prev = RenderTexture.active;
                RenderTexture.active = target;
                var read = new Texture2D(128, 128, TextureFormat.RGBA32, false);
                read.ReadPixels(new Rect(0, 0, 128, 128), 0, 0);
                read.Apply(false, false);
                RenderTexture.active = prev;
                cam.targetTexture = null;
                target.Release();
                Object.DestroyImmediate(target);

                Put("render." + modeName + "." + caseName + ".center", ReadRgb(read, 64, 64));
                Put("render." + modeName + "." + caseName + ".mid", ReadRgb(read, 86, 64));
                Put("render." + modeName + "." + caseName + ".outside", ReadRgb(read, 122, 64));

                Object.DestroyImmediate(read);
                Object.DestroyImmediate(parent);
            }
        }

        rendererData.renderingMode = RenderingMode.Forward;
        rendererData.SetDirty();
        yield return null;

        var cullRt = new RenderTexture(64, 64, 24, RenderTextureFormat.ARGB32) { name = "CullRT" };
        cam.targetTexture = cullRt;

        // 2. VisibleLight.localToWorldMatrix across scale/hierarchy cases via ScriptableRenderContext.Cull.
        Matrix4x4? capturedVl = null;
        bool captureVlNext = false;
        string captureTargetName = null;
        Action<ScriptableRenderContext, Camera> onBeginCam = (ctx, c) =>
        {
            if (!captureVlNext || c != cam) return;
            captureVlNext = false;
            if (!c.TryGetCullingParameters(out var cp)) return;
            var cr = ctx.Cull(ref cp);
            for (int i = 0; i < cr.visibleLights.Length; i++)
            {
                var vl = cr.visibleLights[i];
                if (vl.light != null && vl.light.name == captureTargetName)
                {
                    capturedVl = vl.localToWorldMatrix;
                    break;
                }
            }
        };
        RenderPipelineManager.beginCameraRendering += onBeginCam;

        void RecordVisibleLightCase(string key, LightType type, Vector3 parentPos, Quaternion parentRot, Vector3 parentScale,
            Vector3 childLocalPos, Quaternion childLocalRot, Vector3 childLocalScale)
        {
            var parent = new GameObject("P_" + key);
            parent.transform.localPosition = parentPos;
            parent.transform.localRotation = parentRot;
            parent.transform.localScale = parentScale;
            var child = new GameObject("L_" + key);
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = childLocalPos;
            child.transform.localRotation = childLocalRot;
            child.transform.localScale = childLocalScale;
            var light = child.AddComponent<Light>();
            light.type = type;
            light.intensity = 2f;
            light.range = 8f;
            light.spotAngle = 95f;
            light.shadows = LightShadows.None;

            capturedVl = null;
            captureTargetName = child.name;
            captureVlNext = true;
            cam.Render();
            Put("vl." + key + ".found", capturedVl.HasValue);
            if (capturedVl.HasValue)
                Put("vl." + key + ".matrix", EncodeMatrix(capturedVl.Value));
            Object.DestroyImmediate(parent);
        }

        RecordVisibleLightCase("spot_unscaled", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.Euler(10f, 25f, 5f), Vector3.one,
            new Vector3(0.2f, -0.1f, 0.3f), Quaternion.Euler(80f, 15f, -10f), Vector3.one);
        RecordVisibleLightCase("spot_parent_scaled_down", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.Euler(10f, 25f, 5f), new Vector3(0.47f, 0.47f, 0.47f),
            new Vector3(0.2f, -0.1f, 0.3f), Quaternion.Euler(80f, 15f, -10f), Vector3.one);
        RecordVisibleLightCase("spot_self_scaled_up", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.Euler(10f, 25f, 5f), Vector3.one,
            new Vector3(0.2f, -0.1f, 0.3f), Quaternion.Euler(80f, 15f, -10f), new Vector3(2.5f, 2.5f, 2.5f));
        RecordVisibleLightCase("spot_sheared_parent", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.Euler(35f, 20f, 15f), new Vector3(0.5f, 2f, 0.5f),
            new Vector3(0.3f, 0.2f, -0.1f), Quaternion.Euler(45f, 30f, -15f), new Vector3(1.5f, 0.8f, 2f));
        RecordVisibleLightCase("spot_neg_self", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.identity, Vector3.one,
            Vector3.zero, Quaternion.Euler(70f, 30f, 10f), new Vector3(-1f, 1f, 1f));
        RecordVisibleLightCase("spot_neg_parent", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.Euler(0f, 30f, 0f), new Vector3(-1f, 2f, 1f),
            new Vector3(0.5f, -0.2f, 0.1f), Quaternion.Euler(45f, 20f, 10f), Vector3.one);
        RecordVisibleLightCase("spot_zero_self", LightType.Spot,
            new Vector3(0f, 2f, 0f), Quaternion.identity, Vector3.one,
            Vector3.zero, Quaternion.Euler(90f, 0f, 0f), Vector3.zero);
        RecordVisibleLightCase("dir_scaled_parent", LightType.Directional,
            new Vector3(1f, 3f, -2f), Quaternion.Euler(20f, 40f, 0f), new Vector3(0.4f, 2f, 3f),
            new Vector3(0.5f, 0f, 0f), Quaternion.Euler(30f, -15f, 10f), new Vector3(0.5f, 0.5f, 0.5f));
        RecordVisibleLightCase("point_scaled_parent", LightType.Point,
            new Vector3(0f, 1.5f, 0f), Quaternion.Euler(0f, 45f, 0f), new Vector3(1.07f, 1.07f, 1.07f),
            new Vector3(0.1f, 0.2f, 0.3f), Quaternion.Euler(15f, 25f, 35f), Vector3.one);

        RenderPipelineManager.beginCameraRendering -= onBeginCam;

        // 3. BatchCullingContext.localToWorldMatrix for a shadow-casting scaled Directional light.
        Matrix4x4? brgLightMatrix = null;
        int brgTargetId = 0;
        var brg = new BatchRendererGroup((group, cullingContext, cullingOutput, userContext) =>
        {
            if (cullingContext.viewType == BatchCullingViewType.Light && cullingContext.viewID.GetInstanceID() == brgTargetId)
                brgLightMatrix = cullingContext.localToWorldMatrix;
            return default;
        }, IntPtr.Zero);
        try
        {
            var parent = new GameObject("BrgP_dir_scaled");
            parent.transform.SetPositionAndRotation(new Vector3(0f, 2f, 0f), Quaternion.Euler(15f, 20f, 0f));
            parent.transform.localScale = new Vector3(0.47f, 2f, 0.5f);
            var child = new GameObject("BrgL_dir_scaled");
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(0.1f, 0f, 0f);
            child.transform.localRotation = Quaternion.Euler(75f, 10f, 0f);
            child.transform.localScale = new Vector3(3f, 3f, 3f);
            var light = child.AddComponent<Light>();
            light.type = LightType.Directional;
            light.intensity = 2f;
            light.shadows = LightShadows.Hard;

            brgLightMatrix = null;
            brgTargetId = light.GetInstanceID();
            cam.Render();
            Put("brg.dir_scaled.found", brgLightMatrix.HasValue);
            if (brgLightMatrix.HasValue)
                Put("brg.dir_scaled.matrix", EncodeMatrix(brgLightMatrix.Value));
            Object.DestroyImmediate(parent);
        }
        finally
        {
            brg.Dispose();
        }

        cam.targetTexture = null;
        cullRt.Release();
        Object.DestroyImmediate(cullRt);
        foreach (var m in materials) Object.DestroyImmediate(m);
        foreach (var g in made) Object.DestroyImmediate(g);
    }

    static void Put(string key, object value)
    {
        if (!s_Keys.Add(key)) key = key + "#" + s_Keys.Count;
        string json = value switch
        {
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            int[] a => "[" + string.Join(",", Array.ConvertAll(a, x => x.ToString(CultureInfo.InvariantCulture))) + "]",
            _ => "\"" + Escape(value.ToString()) + "\"",
        };
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(json).Append("}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n");
}
