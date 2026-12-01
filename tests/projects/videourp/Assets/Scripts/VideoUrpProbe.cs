using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.Video;

/// <summary>
/// Measures VideoPlayer CameraFarPlane and CameraNearPlane rendering under URP:
/// alpha blending, opaque depth occlusion, skybox composition, aspect ratio modes
/// (FitHorizontally, FitVertically, FitInside, Stretch, NoScaling), orthographic camera,
/// camera cullingMask layer filtering, simultaneous Far+Near planes, and transparent
/// sorting order. Writes values.jsonl and cam_*.png into VIDEO_URP_PROBE_OUT.
/// </summary>
public class VideoUrpProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Warnings = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Run() => new GameObject("VideoUrpProbe").AddComponent<VideoUrpProbe>();

    void Record(string key, object value)
    {
        string json = value switch
        {
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            float f => f.ToString("R", CultureInfo.InvariantCulture),
            string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
            _ => "\"" + value + "\"",
        };
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(json).Append("}\n");
    }

    static readonly (string name, VideoRenderMode mode, float alpha, VideoAspectRatio aspect, bool sky, bool ortho)[] s_Cases =
    {
        ("far_opaque", VideoRenderMode.CameraFarPlane, 1f, VideoAspectRatio.FitHorizontally, false, false),
        ("far_half", VideoRenderMode.CameraFarPlane, 0.5f, VideoAspectRatio.FitHorizontally, false, false),
        ("far_sky", VideoRenderMode.CameraFarPlane, 0.5f, VideoAspectRatio.FitHorizontally, true, false),
        ("far_inside", VideoRenderMode.CameraFarPlane, 1f, VideoAspectRatio.FitInside, false, false),
        ("near_half", VideoRenderMode.CameraNearPlane, 0.5f, VideoAspectRatio.FitHorizontally, false, false),
        ("near_inside", VideoRenderMode.CameraNearPlane, 1f, VideoAspectRatio.FitInside, false, false),
        ("near_stretch", VideoRenderMode.CameraNearPlane, 0.75f, VideoAspectRatio.Stretch, true, false),
        ("near_noscaling", VideoRenderMode.CameraNearPlane, 1f, VideoAspectRatio.NoScaling, false, false),
        ("far_ortho", VideoRenderMode.CameraFarPlane, 1f, VideoAspectRatio.FitVertically, false, true),
    };

    IEnumerator Start()
    {
        var dir = Environment.GetEnvironmentVariable("VIDEO_URP_PROBE_OUT") ?? "/tmp/videourp";
        Directory.CreateDirectory(dir);
        Application.LogCallback onLog = (msg, _, type) =>
        {
            if (type == LogType.Warning || type == LogType.Error)
                m_Warnings.Add(type + ":" + msg);
        };
        Application.logMessageReceived += onLog;
        try
        {
            Record("rp.isUrp", GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset);
#if UNITY_EDITOR
            var clip = UnityEditor.AssetDatabase.LoadAssetAtPath<VideoClip>("Assets/Video/clip.webm");
#else
            VideoClip clip = null;
#endif
            Record("clip.loaded", clip != null);
            if (clip != null)
            {
                foreach (var c in s_Cases)
                    yield return RunSinglePlaneCase(clip, dir, c.name, c.mode, c.alpha, c.aspect, c.sky, c.ortho);
                yield return RunLayerCulledCase(clip, dir);
                yield return RunBothPlanesCase(clip, dir);
                yield return RunTransparentSortCase(clip, dir);
                yield return RunDepthBoundsCase(clip);
            }
            Record("warnings.count", m_Warnings.Count);
            Record("complete", true);
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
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

    static Material MakeUrpUnlit(Color color, bool transparent)
    {
        var shader = Shader.Find("Universal Render Pipeline/Unlit");
        var mat = new Material(shader) { hideFlags = HideFlags.HideAndDontSave };
        mat.SetColor("_BaseColor", color);
        if (transparent)
        {
            mat.SetFloat("_Surface", 1f);
            mat.SetFloat("_Blend", 0f);
            mat.SetInt("_SrcBlend", (int)BlendMode.SrcAlpha);
            mat.SetInt("_DstBlend", (int)BlendMode.OneMinusSrcAlpha);
            mat.SetInt("_ZWrite", 0);
            mat.EnableKeyword("_SURFACE_TYPE_TRANSPARENT");
            mat.renderQueue = (int)RenderQueue.Transparent;
        }
        return mat;
    }

    static Camera CreateProbeCamera(string name, RenderTexture target, bool sky, bool ortho)
    {
        var go = new GameObject("camera " + name);
        var cam = go.AddComponent<Camera>();
        cam.enabled = false;
        cam.clearFlags = sky ? CameraClearFlags.Skybox : CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0f, 0.5f, 0f, 1f);
        cam.targetTexture = target;
        cam.orthographic = ortho;
        cam.orthographicSize = 2f;
        cam.transform.position = new Vector3(0f, 0f, -5f);
        var urpData = cam.GetUniversalAdditionalCameraData();
        urpData.renderPostProcessing = false;
        return cam;
    }

    static IEnumerator PrepareToFrame5(VideoPlayer player)
    {
        long lastReady = -2;
        player.sendFrameReadyEvents = true;
        player.frameReady += (p, f) => lastReady = f;
        player.Prepare();
        for (int i = 0; i < 300 && !player.isPrepared; i++) yield return null;
        player.Pause();
        for (int i = 0; i < 300 && lastReady == -2; i++) yield return null;
        player.frame = 5;
        for (int i = 0; i < 300 && lastReady != 5; i++) yield return null;
        for (int i = 0; i < 2; i++) yield return null;
    }

    IEnumerator RunSinglePlaneCase(VideoClip clip, string dir, string name, VideoRenderMode mode,
        float alpha, VideoAspectRatio aspect, bool sky, bool ortho)
    {
        var target = new RenderTexture(160, 90, 24, RenderTextureFormat.ARGB32);
        var cam = CreateProbeCamera(name, target, sky, ortho);
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        var cubeMat = MakeUrpUnlit(Color.red, false);
        cube.GetComponent<Renderer>().sharedMaterial = cubeMat;
        cube.transform.rotation = Quaternion.Euler(20f, 30f, 0f);

        var go = new GameObject("player " + name);
        var player = go.AddComponent<VideoPlayer>();
        player.playOnAwake = false;
        player.audioOutputMode = VideoAudioOutputMode.None;
        player.renderMode = mode;
        player.targetCamera = cam;
        player.targetCameraAlpha = alpha;
        player.aspectRatio = aspect;
        player.clip = clip;

        yield return PrepareToFrame5(player);
        cam.Render();
        RecordAndSave(target, dir, "cam_" + name);

        player.Stop();
        DestroyImmediate(go);
        DestroyImmediate(cube);
        DestroyImmediate(cubeMat);
        DestroyImmediate(cam.gameObject);
        yield return null;
        target.Release();
        DestroyImmediate(target);
    }

    IEnumerator RunLayerCulledCase(VideoClip clip, string dir)
    {
        var target = new RenderTexture(160, 90, 24, RenderTextureFormat.ARGB32);
        var cam = CreateProbeCamera("layer_culled", target, false, false);
        cam.cullingMask &= ~(1 << 8);
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        var cubeMat = MakeUrpUnlit(Color.red, false);
        cube.GetComponent<Renderer>().sharedMaterial = cubeMat;

        var go = new GameObject("player layer_culled") { layer = 8 };
        var player = go.AddComponent<VideoPlayer>();
        player.playOnAwake = false;
        player.audioOutputMode = VideoAudioOutputMode.None;
        player.renderMode = VideoRenderMode.CameraNearPlane;
        player.targetCamera = cam;
        player.targetCameraAlpha = 1f;
        player.aspectRatio = VideoAspectRatio.Stretch;
        player.clip = clip;

        yield return PrepareToFrame5(player);
        cam.Render();
        var (center, corner) = RecordAndSave(target, dir, "cam_layer_culled");
        // If culled properly, corner is solid green background (0, ~128, 0) and center is pure red cube (~255, 0, 0).
        Record("layer_culled.cornerIsGreenBg", corner.r < 10 && corner.g > 110 && corner.b < 10);
        Record("layer_culled.centerIsRedCube", center.r > 240 && center.g < 10 && center.b < 10);

        player.Stop();
        DestroyImmediate(go);
        DestroyImmediate(cube);
        DestroyImmediate(cubeMat);
        DestroyImmediate(cam.gameObject);
        yield return null;
        target.Release();
        DestroyImmediate(target);
    }

    IEnumerator RunBothPlanesCase(VideoClip clip, string dir)
    {
        var target = new RenderTexture(160, 90, 24, RenderTextureFormat.ARGB32);
        var cam = CreateProbeCamera("both_planes", target, false, false);
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        var cubeMat = MakeUrpUnlit(Color.red, false);
        cube.GetComponent<Renderer>().sharedMaterial = cubeMat;
        cube.transform.rotation = Quaternion.Euler(20f, 30f, 0f);

        var farGo = new GameObject("player both_far");
        var farPlayer = farGo.AddComponent<VideoPlayer>();
        farPlayer.playOnAwake = false;
        farPlayer.audioOutputMode = VideoAudioOutputMode.None;
        farPlayer.renderMode = VideoRenderMode.CameraFarPlane;
        farPlayer.targetCamera = cam;
        farPlayer.targetCameraAlpha = 1f;
        farPlayer.aspectRatio = VideoAspectRatio.Stretch;
        farPlayer.clip = clip;

        var nearGo = new GameObject("player both_near");
        var nearPlayer = nearGo.AddComponent<VideoPlayer>();
        nearPlayer.playOnAwake = false;
        nearPlayer.audioOutputMode = VideoAudioOutputMode.None;
        nearPlayer.renderMode = VideoRenderMode.CameraNearPlane;
        nearPlayer.targetCamera = cam;
        nearPlayer.targetCameraAlpha = 0.5f;
        nearPlayer.aspectRatio = VideoAspectRatio.FitInside;
        nearPlayer.clip = clip;

        yield return PrepareToFrame5(farPlayer);
        yield return PrepareToFrame5(nearPlayer);
        cam.Render();
        RecordAndSave(target, dir, "cam_both_planes");

        farPlayer.Stop();
        nearPlayer.Stop();
        DestroyImmediate(farGo);
        DestroyImmediate(nearGo);
        DestroyImmediate(cube);
        DestroyImmediate(cubeMat);
        DestroyImmediate(cam.gameObject);
        yield return null;
        target.Release();
        DestroyImmediate(target);
    }

    IEnumerator RunTransparentSortCase(VideoClip clip, string dir)
    {
        var target = new RenderTexture(160, 90, 24, RenderTextureFormat.ARGB32);
        var cam = CreateProbeCamera("transparent_sort", target, false, false);
        var quad = GameObject.CreatePrimitive(PrimitiveType.Quad);
        var quadMat = MakeUrpUnlit(new Color(0f, 0f, 1f, 0.5f), true);
        quad.GetComponent<Renderer>().sharedMaterial = quadMat;
        quad.transform.localScale = new Vector3(2.2f, 2.2f, 1f);

        var farGo = new GameObject("player trans_far");
        var farPlayer = farGo.AddComponent<VideoPlayer>();
        farPlayer.playOnAwake = false;
        farPlayer.audioOutputMode = VideoAudioOutputMode.None;
        farPlayer.renderMode = VideoRenderMode.CameraFarPlane;
        farPlayer.targetCamera = cam;
        farPlayer.targetCameraAlpha = 1f;
        farPlayer.aspectRatio = VideoAspectRatio.Stretch;
        farPlayer.clip = clip;

        yield return PrepareToFrame5(farPlayer);
        cam.Render();
        RecordAndSave(target, dir, "cam_trans_far");

        // Control: observe Unity's exact state & rendering when renderMode changes on a paused prepared player.
        farPlayer.renderMode = VideoRenderMode.CameraNearPlane;
        farPlayer.targetCameraAlpha = 0.5f;
        Record("modeSwitch.afterSet.isPrepared", farPlayer.isPrepared);
        Record("modeSwitch.afterSet.isPlaying", farPlayer.isPlaying);
        Record("modeSwitch.afterSet.isPaused", farPlayer.isPaused);
        Record("modeSwitch.afterSet.frame", farPlayer.frame);
        Record("modeSwitch.afterSet.textureNotNull", farPlayer.texture != null);
        cam.Render();
        var (_, immCorner) = ReadPixelsCornerAndCenter(target);
        Record("modeSwitch.immediate.drawsVideo", !(immCorner.r < 10 && immCorner.g > 110 && immCorner.b < 10));
        yield return null;
        cam.Render();
        var (yieldCenter, yieldCorner) = ReadPixelsCornerAndCenter(target);
        Record("modeSwitch.afterYield.drawsVideo", !(yieldCorner.r < 10 && yieldCorner.g > 110 && yieldCorner.b < 10));
        // On CameraNearPlane (alpha 0.5 over 0.5 blue transparent quad), center red channel is ~20
        // (vs ~10 if still on CameraFarPlane at alpha 0.5 under the 0.5 blue quad).
        Record("modeSwitch.afterYield.centerRed", (int)yieldCenter.r);
        // Switch back to CameraFarPlane and StepForward before yielding to test whether StepForward clears the pending switch (Unity keeps it pending until the next update).
        farPlayer.renderMode = VideoRenderMode.CameraFarPlane;
        farPlayer.StepForward();
        cam.Render();
        var (_, stepImmCorner) = ReadPixelsCornerAndCenter(target);
        Record("modeSwitch.afterStepImmediate.drawsVideo", !(stepImmCorner.r < 10 && stepImmCorner.g > 110 && stepImmCorner.b < 10));
        yield return null;
        cam.Render();
        var (_, stepCorner) = ReadPixelsCornerAndCenter(target);
        Record("modeSwitch.afterStep.drawsVideo", !(stepCorner.r < 10 && stepCorner.g > 110 && stepCorner.b < 10));

        farPlayer.Stop();
        DestroyImmediate(farGo);

        // Fresh CameraNearPlane player in front of the transparent blue quad.
        var nearGo = new GameObject("player trans_near");
        var nearPlayer = nearGo.AddComponent<VideoPlayer>();
        nearPlayer.playOnAwake = false;
        nearPlayer.audioOutputMode = VideoAudioOutputMode.None;
        nearPlayer.renderMode = VideoRenderMode.CameraNearPlane;
        nearPlayer.targetCamera = cam;
        nearPlayer.targetCameraAlpha = 0.5f;
        nearPlayer.aspectRatio = VideoAspectRatio.Stretch;
        nearPlayer.clip = clip;

        yield return PrepareToFrame5(nearPlayer);
        cam.Render();
        RecordAndSave(target, dir, "cam_trans_near");

        nearPlayer.Stop();
        DestroyImmediate(nearGo);
        DestroyImmediate(quad);
        DestroyImmediate(quadMat);
        DestroyImmediate(cam.gameObject);
        yield return null;
        target.Release();
        DestroyImmediate(target);
    }

    /// <summary>Measures exact depth-boundary placement of CameraNearPlane and CameraFarPlane
    /// across two clip ranges ((near=0.3, far=1000) and (near=0.3, far=100)) by bracketing an
    /// opaque blue quad from both below and above against an opaque video plane.</summary>
    IEnumerator RunDepthBoundsCase(VideoClip clip)
    {
        var target = new RenderTexture(64, 64, 24, RenderTextureFormat.ARGB32);
        var cam = CreateProbeCamera("depth_bounds", target, false, false);
        cam.transform.position = Vector3.zero;
        cam.nearClipPlane = 0.3f;
        cam.farClipPlane = 1000f;

        var quad = GameObject.CreatePrimitive(PrimitiveType.Quad);
        var quadMat = MakeUrpUnlit(new Color(0f, 0f, 1f, 1f), false);
        quad.GetComponent<Renderer>().sharedMaterial = quadMat;

        // Near plane: measured offset 0.00005 * range (0.3 + 999.7 * 0.00005 = 0.349985 at far=1000;
        // 0.3 + 99.7 * 0.00005 = 0.304985 at far=100).
        var nearGo = new GameObject("player depth_near");
        var nearPlayer = nearGo.AddComponent<VideoPlayer>();
        nearPlayer.playOnAwake = false;
        nearPlayer.audioOutputMode = VideoAudioOutputMode.None;
        nearPlayer.renderMode = VideoRenderMode.CameraNearPlane;
        nearPlayer.targetCamera = cam;
        nearPlayer.targetCameraAlpha = 1f;
        nearPlayer.aspectRatio = VideoAspectRatio.Stretch;
        nearPlayer.clip = clip;
        yield return PrepareToFrame5(nearPlayer);

        foreach (var (label, z) in new[] { ("at032", 0.32f), ("at038", 0.38f) })
        {
            quad.transform.position = new Vector3(0f, 0f, z);
            quad.transform.localScale = new Vector3(z * 2f, z * 2f, 1f);
            cam.Render();
            var (c, _) = ReadPixelsCornerAndCenter(target);
            Record($"depthBounds.near.{label}.quadInFront", c.b > 200 && c.r < 50);
        }
        cam.farClipPlane = 100f;
        foreach (var (label, z) in new[] { ("far100_at0302", 0.302f), ("far100_at0308", 0.308f) })
        {
            quad.transform.position = new Vector3(0f, 0f, z);
            quad.transform.localScale = new Vector3(z * 2f, z * 2f, 1f);
            cam.Render();
            var (c, _) = ReadPixelsCornerAndCenter(target);
            Record($"depthBounds.near.{label}.quadInFront", c.b > 200 && c.r < 50);
        }
        nearPlayer.Stop();
        DestroyImmediate(nearGo);

        // Far plane: bracket from both below and above across far=1000 and far=100.
        cam.farClipPlane = 1000f;
        var farGo = new GameObject("player depth_far");
        var farPlayer = farGo.AddComponent<VideoPlayer>();
        farPlayer.playOnAwake = false;
        farPlayer.audioOutputMode = VideoAudioOutputMode.None;
        farPlayer.renderMode = VideoRenderMode.CameraFarPlane;
        farPlayer.targetCamera = cam;
        farPlayer.targetCameraAlpha = 1f;
        farPlayer.aspectRatio = VideoAspectRatio.Stretch;
        farPlayer.clip = clip;
        yield return PrepareToFrame5(farPlayer);

        foreach (var (label, z) in new[] { ("at900", 900f), ("at985", 985f), ("at989", 989f), ("at991", 991f), ("at995", 995f) })
        {
            quad.transform.position = new Vector3(0f, 0f, z);
            quad.transform.localScale = new Vector3(z * 2f, z * 2f, 1f);
            cam.Render();
            var (c, _) = ReadPixelsCornerAndCenter(target);
            Record($"depthBounds.far.{label}.quadInFront", c.b > 200 && c.r < 50);
        }
        cam.farClipPlane = 100f;
        foreach (var (label, z) in new[] { ("far100_at98_5", 98.5f), ("far100_at99_5", 99.5f) })
        {
            quad.transform.position = new Vector3(0f, 0f, z);
            quad.transform.localScale = new Vector3(z * 2f, z * 2f, 1f);
            cam.Render();
            var (c, _) = ReadPixelsCornerAndCenter(target);
            Record($"depthBounds.far.{label}.quadInFront", c.b > 200 && c.r < 50);
        }
        farPlayer.Stop();
        DestroyImmediate(farGo);

        DestroyImmediate(quad);
        DestroyImmediate(quadMat);
        DestroyImmediate(cam.gameObject);
        yield return null;
        target.Release();
        DestroyImmediate(target);
    }

    static (Color32 center, Color32 corner) ReadPixelsCornerAndCenter(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBA32, false);
        tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        tex.Apply();
        RenderTexture.active = prev;
        Color32 center = tex.GetPixel(rt.width / 2, rt.height / 2);
        Color32 corner = tex.GetPixel(4, 4);
        DestroyImmediate(tex);
        return (center, corner);
    }

    (Color32 center, Color32 corner) RecordAndSave(RenderTexture rt, string dir, string stem)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGBA32, false);
        tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        tex.Apply();
        RenderTexture.active = prev;

        File.WriteAllBytes(Path.Combine(dir, stem + ".png"), tex.EncodeToPNG());
        Color32 center = tex.GetPixel(rt.width / 2, rt.height / 2);
        Color32 corner = tex.GetPixel(4, 4);
        Color32 leftMid = tex.GetPixel(rt.width / 4, rt.height / 2);
        Record(stem + ".nonBlack", (center.r + center.g + center.b + corner.r + corner.g + corner.b) > 0);
        Record(stem + ".leftMidNonZero", (leftMid.r + leftMid.g + leftMid.b) > 0);
        DestroyImmediate(tex);
        return (center, corner);
    }
}
