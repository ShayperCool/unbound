using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;

public class UrpRealtimeProbe : MonoBehaviour
{
    const int Width = 160, Height = 90;
    const int SphereLayer = 8;

    string m_Out;
    readonly StringBuilder m_Values = new StringBuilder();
    readonly List<string> m_Errors = new List<string>();
    GameObject m_Room;
    Material m_FrontMat;
    GameObject m_SmoothSphere, m_RoughSphere;
    Camera m_Cam;
    ReflectionProbe m_CaptureProbe;
    string m_CaptureTag;
    bool m_CaptureRecorded;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("URP_REALTIME_PROBE_OUT"))) return;
        new GameObject("UrpRealtimeProbeHost").AddComponent<UrpRealtimeProbe>();
    }

    void OnEnable()
    {
        Application.logMessageReceived += OnLog;
        RenderPipelineManager.beginCameraRendering += OnBeginCameraRendering;
    }

    void OnDisable()
    {
        Application.logMessageReceived -= OnLog;
        RenderPipelineManager.beginCameraRendering -= OnBeginCameraRendering;
    }

    void OnBeginCameraRendering(ScriptableRenderContext context, Camera cam)
    {
        if (m_CaptureProbe == null || m_CaptureRecorded || cam.cameraType != CameraType.Reflection) return;
        m_CaptureRecorded = true;
        AddNum(m_CaptureTag + ".cam_fov", cam.fieldOfView);
        AddStr(m_CaptureTag + ".cam_ortho", cam.orthographic.ToString().ToLowerInvariant());
        if (!cam.TryGetCullingParameters(out var cp))
        {
            AddStr(m_CaptureTag + ".cull_ok", "false");
            return;
        }
        AddStr(m_CaptureTag + ".cull_ok", "true");
        var cull = context.Cull(ref cp);
        var probes = cull.visibleReflectionProbes;
        AddNum(m_CaptureTag + ".visible_count", probes.Length);
        bool found = false;
        Texture foundTex = null;
        for (int i = 0; i < probes.Length; i++)
        {
            if (probes[i].reflectionProbe == m_CaptureProbe)
            {
                found = true;
                foundTex = probes[i].texture;
                break;
            }
        }
        AddStr(m_CaptureTag + ".self_visible", found.ToString().ToLowerInvariant());
        AddStr(m_CaptureTag + ".self_tex_null", (foundTex == null).ToString().ToLowerInvariant());
        AddStr(m_CaptureTag + ".self_tex_name", foundTex != null ? foundTex.name : "null");
        AddStr(m_CaptureTag + ".self_tex_same_rt", (foundTex != null && foundTex == m_CaptureProbe.realtimeTexture).ToString().ToLowerInvariant());
        AddNum(m_CaptureTag + ".self_tex_width", foundTex != null ? foundTex.width : -1);
    }

    void OnLog(string msg, string stack, LogType type)
    {
        if (type == LogType.Error || type == LogType.Exception)
            m_Errors.Add(type + ":" + msg.Replace("\r", "").Replace("\n", "\\n"));
    }

    static string Q(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n") + "\"";
    static string F(float v) => v.ToString("0.0000", CultureInfo.InvariantCulture);
    void AddStr(string k, string v) => m_Values.Append("{\"k\":").Append(Q(k)).Append(",\"v\":").Append(Q(v)).Append("}\n");
    void AddNum(string k, float v) => m_Values.Append("{\"k\":").Append(Q(k)).Append(",\"v\":").Append(F(v)).Append("}\n");

    void AddColor(string prefix, Color c)
    {
        AddNum(prefix + ".r", c.r);
        AddNum(prefix + ".g", c.g);
        AddNum(prefix + ".b", c.b);
    }

    IEnumerator Start()
    {
        m_Out = Environment.GetEnvironmentVariable("URP_REALTIME_PROBE_OUT");
        Directory.CreateDirectory(m_Out);
        AddStr("color_space", QualitySettings.activeColorSpace.ToString());
        AddStr("quality_realtime_probes", QualitySettings.realtimeReflectionProbes.ToString().ToLowerInvariant());

        BuildRoom();

        // Wait enough frames for the scene-serialized OnAwake AllFacesAtOnce LDR probe to complete.
        for (int i = 0; i < 6; i++) yield return null;

        var sceneProbeGo = GameObject.Find("SceneLdrProbe");
        var sceneProbe = sceneProbeGo != null ? sceneProbeGo.GetComponent<ReflectionProbe>() : null;
        AddStr("scene_ldr.present", (sceneProbe != null).ToString().ToLowerInvariant());
        if (sceneProbe != null)
        {
            InspectProbe("scene_ldr", sceneProbe);
            CaptureSpheres("scene_ldr");
            sceneProbe.enabled = false;
        }

        // 2. ViaScripting HDR probe with emissive > 1.0 radiance on +Z wall.
        m_FrontMat.EnableKeyword("_EMISSION");
        m_FrontMat.SetColor("_EmissionColor", new Color(3.0f, 1.2f, 0.2f, 1f));
        var hdrGo = new GameObject("HdrProbe");
        hdrGo.transform.position = new Vector3(0f, 1.5f, 0f);
        var hdrProbe = hdrGo.AddComponent<ReflectionProbe>();
        hdrProbe.mode = ReflectionProbeMode.Realtime;
        hdrProbe.refreshMode = ReflectionProbeRefreshMode.ViaScripting;
        hdrProbe.timeSlicingMode = ReflectionProbeTimeSlicingMode.NoTimeSlicing;
        hdrProbe.resolution = 32;
        hdrProbe.hdr = true;
        hdrProbe.size = new Vector3(20f, 10f, 20f);
        hdrProbe.cullingMask = ~(1 << SphereLayer);
        hdrProbe.clearFlags = ReflectionProbeClearFlags.SolidColor;
        hdrProbe.backgroundColor = Color.black;
        AddStr("hdr.before_null", (hdrProbe.realtimeTexture == null).ToString().ToLowerInvariant());
        int hdrId = hdrProbe.RenderProbe();
        AddStr("hdr.finished_same_frame", hdrProbe.IsFinishedRendering(hdrId).ToString().ToLowerInvariant());
        for (int i = 0; i < 6 && !hdrProbe.IsFinishedRendering(hdrId); i++) yield return null;
        AddStr("hdr.finished_after", hdrProbe.IsFinishedRendering(hdrId).ToString().ToLowerInvariant());
        yield return null;
        InspectProbe("hdr", hdrProbe);
        CaptureSpheres("hdr_spheres");
        Destroy(hdrGo);
        yield return null;

        // 3. EveryFrame LDR probe updates when wall color changes.
        m_FrontMat.SetColor("_EmissionColor", Color.black);
        m_FrontMat.SetColor("_BaseColor", new Color(0.9f, 0.35f, 0.1f, 1f));
        var efGo = new GameObject("EveryFrameProbe");
        efGo.transform.position = new Vector3(0f, 1.5f, 0f);
        var efProbe = efGo.AddComponent<ReflectionProbe>();
        efProbe.mode = ReflectionProbeMode.Realtime;
        efProbe.refreshMode = ReflectionProbeRefreshMode.EveryFrame;
        efProbe.timeSlicingMode = ReflectionProbeTimeSlicingMode.NoTimeSlicing;
        efProbe.resolution = 32;
        efProbe.hdr = false;
        efProbe.size = new Vector3(20f, 10f, 20f);
        efProbe.cullingMask = ~(1 << SphereLayer);
        efProbe.clearFlags = ReflectionProbeClearFlags.SolidColor;
        efProbe.backgroundColor = Color.black;
        m_CaptureProbe = efProbe;
        m_CaptureTag = "every_frame_cull_first";
        m_CaptureRecorded = false;
        yield return null;
        yield return null;
        AddStr("every_frame_cull_first.recorded", m_CaptureRecorded.ToString().ToLowerInvariant());
        AddColor("every_frame.before.face4", ReadCubePixel(efProbe.realtimeTexture, CubemapFace.PositiveZ, 0, 16, 16));
        m_FrontMat.SetColor("_BaseColor", new Color(0.85f, 0.1f, 0.85f, 1f));
        m_CaptureTag = "every_frame_cull_second";
        m_CaptureRecorded = false;
        yield return null;
        yield return null;
        AddStr("every_frame_cull_second.recorded", m_CaptureRecorded.ToString().ToLowerInvariant());
        m_CaptureProbe = null;
        AddColor("every_frame.after.face4", ReadCubePixel(efProbe.realtimeTexture, CubemapFace.PositiveZ, 0, 16, 16));
        Destroy(efGo);
        yield return null;

        // 4. QualitySettings.realtimeReflectionProbes = false suppresses rendering.
        QualitySettings.realtimeReflectionProbes = false;
        var disGo = new GameObject("DisabledProbe");
        disGo.transform.position = new Vector3(0f, 1.5f, 0f);
        var disProbe = disGo.AddComponent<ReflectionProbe>();
        disProbe.mode = ReflectionProbeMode.Realtime;
        disProbe.refreshMode = ReflectionProbeRefreshMode.ViaScripting;
        disProbe.timeSlicingMode = ReflectionProbeTimeSlicingMode.NoTimeSlicing;
        disProbe.resolution = 32;
        disProbe.hdr = false;
        disProbe.cullingMask = ~(1 << SphereLayer);
        disProbe.RenderProbe();
        yield return null;
        yield return null;
        yield return null;
        AddStr("disabled.texture_null", (disProbe.realtimeTexture == null).ToString().ToLowerInvariant());
        Destroy(disGo);
        QualitySettings.realtimeReflectionProbes = true;
        yield return null;

        // 5. Camera.RenderToCubemap under URP.
        m_FrontMat.SetColor("_BaseColor", new Color(0.9f, 0.35f, 0.1f, 1f));
        var cubeCamGo = new GameObject("CubeCam");
        cubeCamGo.transform.position = new Vector3(0f, 1.5f, 0f);
        var cubeCam = cubeCamGo.AddComponent<Camera>();
        cubeCam.enabled = false;
        cubeCam.cullingMask = ~(1 << SphereLayer);
        cubeCam.clearFlags = CameraClearFlags.SolidColor;
        cubeCam.backgroundColor = Color.black;
        cubeCam.allowHDR = true;
        var rtCube = new RenderTexture(32, 32, 16, RenderTextureFormat.ARGBHalf)
        {
            dimension = TextureDimension.Cube,
            useMipMap = false,
        };
        rtCube.Create();
        bool ok = cubeCam.RenderToCubemap(rtCube, 63);
        AddStr("render_to_cubemap.ok", ok.ToString().ToLowerInvariant());
        for (int f = 0; f < 6; f++)
            AddColor("render_to_cubemap.face" + f, ReadCubePixel(rtCube, (CubemapFace)f, 0, 16, 16));
        AddColor("render_to_cubemap.face4_top", ReadCubePixel(rtCube, CubemapFace.PositiveZ, 0, 16, 2));
        AddColor("render_to_cubemap.face4_bottom", ReadCubePixel(rtCube, CubemapFace.PositiveZ, 0, 16, 29));
        rtCube.Release();
        Destroy(rtCube);
        Destroy(cubeCamGo);

        AddStr("errors", string.Join("||", m_Errors));
        m_Values.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(m_Out, "values.jsonl"), m_Values.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    void BuildRoom()
    {
        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = Color.black;
        RenderSettings.skybox = null;

        var litShader = Shader.Find("Universal Render Pipeline/Lit");
        var unlitShader = Shader.Find("Universal Render Pipeline/Unlit");

        m_Room = new GameObject("Room");
        // 6 unlit walls so probe colors are deterministic & independent of shadow bias,
        // plus a bright white stripe near the top of the +Z wall to pin Y orientation.
        MakeWall("WallPosX", new Vector3(5f, 1.5f, 0f), new Vector3(0.2f, 10f, 10f), unlitShader, new Color(0.9f, 0.1f, 0.1f, 1f));
        MakeWall("WallNegX", new Vector3(-5f, 1.5f, 0f), new Vector3(0.2f, 10f, 10f), unlitShader, new Color(0.1f, 0.85f, 0.9f, 1f));
        MakeWall("WallPosY", new Vector3(0f, 6.5f, 0f), new Vector3(10f, 0.2f, 10f), unlitShader, new Color(0.9f, 0.85f, 0.1f, 1f));
        MakeWall("WallNegY", new Vector3(0f, -3.5f, 0f), new Vector3(10f, 0.2f, 10f), unlitShader, new Color(0.1f, 0.8f, 0.2f, 1f));
        m_FrontMat = MakeWall("WallPosZ", new Vector3(0f, 1.5f, 5f), new Vector3(10f, 10f, 0.2f), litShader, new Color(0.95f, 0.45f, 0.1f, 1f));
        m_FrontMat.SetFloat("_Metallic", 0f);
        m_FrontMat.SetFloat("_Smoothness", 0f);
        // Point light illuminating the +Z Lit wall (so Lit shaders inside reflection probes are exercised).
        var lightGo = new GameObject("RoomLight");
        lightGo.transform.position = new Vector3(0f, 1.5f, 1.5f);
        var pt = lightGo.AddComponent<Light>();
        pt.type = LightType.Point;
        pt.color = Color.white;
        pt.intensity = 30f;
        pt.range = 20f;
        pt.shadows = LightShadows.None;

        // White top stripe on +Z wall (y = 5.0..6.0) to verify cubemap vertical orientation.
        MakeWall("StripePosZTop", new Vector3(0f, 5.2f, 4.8f), new Vector3(9.6f, 1.6f, 0.1f), unlitShader, Color.white);
        MakeWall("WallNegZ", new Vector3(0f, 1.5f, -5f), new Vector3(10f, 10f, 0.2f), unlitShader, new Color(0.15f, 0.25f, 0.95f, 1f));

        // Two metallic spheres on SphereLayer (excluded from probe culling mask so they reflect the room cleanly).
        m_SmoothSphere = MakeSphere("SmoothMetal", new Vector3(-0.9f, 1.5f, 0f), litShader, 1f, 0.95f);
        m_RoughSphere = MakeSphere("RoughMetal", new Vector3(0.9f, 1.5f, 0f), litShader, 1f, 0.45f);

        m_Cam = Camera.main;
        m_Cam.transform.position = new Vector3(0f, 1.5f, -3.2f);
        m_Cam.transform.rotation = Quaternion.identity;
        m_Cam.fieldOfView = 55f;
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = Color.black;
        m_Cam.allowHDR = true;
    }

    Material MakeWall(string name, Vector3 pos, Vector3 scale, Shader shader, Color color)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.transform.SetParent(m_Room.transform, false);
        go.transform.position = pos;
        go.transform.localScale = scale;
        var mat = new Material(shader);
        mat.SetColor("_BaseColor", color);
        go.GetComponent<Renderer>().sharedMaterial = mat;
        return mat;
    }

    GameObject MakeSphere(string name, Vector3 pos, Shader shader, float metallic, float smoothness)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        go.name = name;
        go.layer = SphereLayer;
        go.transform.position = pos;
        go.transform.localScale = Vector3.one * 1.3f;
        var mat = new Material(shader);
        mat.SetColor("_BaseColor", Color.white);
        mat.SetFloat("_Metallic", metallic);
        mat.SetFloat("_Smoothness", smoothness);
        go.GetComponent<Renderer>().sharedMaterial = mat;
        return go;
    }

    void InspectProbe(string prefix, ReflectionProbe probe)
    {
        var rt = probe.realtimeTexture;
        AddStr(prefix + ".has_rt", (rt != null).ToString().ToLowerInvariant());
        if (rt == null) return;
        AddStr(prefix + ".rt_info", rt.format + " " + rt.graphicsFormat + " " + rt.width + " mips=" + rt.mipmapCount + " srgb=" + rt.sRGB);
        AddStr(prefix + ".filter_mode", rt.filterMode.ToString());
        var hdr = probe.textureHDRDecodeValues;
        AddStr(prefix + ".decode", F(hdr.x) + "," + F(hdr.y) + "," + F(hdr.z) + "," + F(hdr.w));
        for (int f = 0; f < 6; f++)
            AddColor(prefix + ".face" + f, ReadCubePixel(rt, (CubemapFace)f, 0, 16, 16));
        AddColor(prefix + ".face4_top", ReadCubePixel(rt, CubemapFace.PositiveZ, 0, 16, 2));
        AddColor(prefix + ".face4_bottom", ReadCubePixel(rt, CubemapFace.PositiveZ, 0, 16, 29));
        if (rt.mipmapCount > 3)
            AddColor(prefix + ".face4_mip3", ReadCubePixel(rt, CubemapFace.PositiveZ, 3, 2, 2));
    }

    Color ReadCubePixel(RenderTexture cube, CubemapFace face, int mip, int x, int y)
    {
        if (cube == null) return Color.magenta;
        int s = Math.Max(1, cube.width >> mip);
        var prev = RenderTexture.active;
        var read = new Texture2D(s, s, TextureFormat.RGBAFloat, false, true);
        Graphics.SetRenderTarget(cube, mip, face);
        read.ReadPixels(new Rect(0, 0, s, s), 0, 0);
        read.Apply();
        // Unity ReadPixels y=0 is bottom of OpenGL framebuffer; read both direct pixel coords cleanly.
        Color c = read.GetPixel(Mathf.Clamp(x, 0, s - 1), Mathf.Clamp(y, 0, s - 1));
        Destroy(read);
        RenderTexture.active = prev;
        return c;
    }

    void CaptureSpheres(string name)
    {
        var rt = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
        rt.Create();
        var prevTarget = m_Cam.targetTexture;
        var prevActive = RenderTexture.active;
        m_Cam.targetTexture = rt;
        m_Cam.Render();
        RenderTexture.active = rt;
        var tex = new Texture2D(Width, Height, TextureFormat.RGBA32, false, false);
        tex.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
        tex.Apply();
        m_Cam.targetTexture = prevTarget;
        RenderTexture.active = prevActive;
        // Sample center of smooth sphere (left) and rough sphere (right).
        AddColor(name + ".smooth_sphere", tex.GetPixel(Width / 3, Height / 2));
        AddColor(name + ".rough_sphere", tex.GetPixel((2 * Width) / 3, Height / 2));
        File.WriteAllBytes(Path.Combine(m_Out, name + ".png"), tex.EncodeToPNG());
        Destroy(tex);
        rt.Release();
        Destroy(rt);
    }
}
