using System;
using System.Collections.Generic;
using System.IO;
using System.Threading;
using UnityEditor;
using UnityEngine;

public sealed class SetupCurrentProbe : MonoBehaviour
{
    static string Output => Environment.GetEnvironmentVariable("CAMERA_SETUP_CURRENT_OUT");
    static string B(bool value) => value ? "true" : "false";
    readonly List<string> rows = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output)) new GameObject(nameof(SetupCurrentProbe)).AddComponent<SetupCurrentProbe>();
    }

    void Row(string key, bool value) => rows.Add("{\"k\":\"" + key + "\",\"v\":" + B(value) + "}");

    void Start()
    {
        var first = new GameObject("Setup Current First").AddComponent<Camera>();
        var second = new GameObject("Setup Current Second").AddComponent<Camera>();
        first.enabled = second.enabled = false;
        first.transform.position = new Vector3(0, 0, -7);
        second.transform.position = new Vector3(6, 5, -4);
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        var visibility = cube.AddComponent<SetupCurrentVisibility>();
        var firstTarget = new RenderTexture(64, 64, 16);
        var secondTarget = new RenderTexture(64, 64, 16);
        first.targetTexture = firstTarget;
        second.targetTexture = secondTarget;
        Row("initial/current-null", Camera.current == null);
        GL.modelview = Matrix4x4.Translate(new Vector3(10, 20, 30));
        var baselineView = GL.modelview;
        Camera.SetupCurrent(first);
        Row("set/first", Camera.current == first);
        Row("set/view-first", GL.modelview == first.worldToCameraMatrix);
        Row("set/target-first", RenderTexture.active == firstTarget);
        Row("set/view-kept-baseline", GL.modelview == baselineView);
        Camera.SetupCurrent(second);
        Row("set/second", Camera.current == second);
        Row("set/view-second", GL.modelview == second.worldToCameraMatrix);
        Row("set/target-second", RenderTexture.active == secondTarget);
        var secondView = GL.modelview;
        Camera.SetupCurrent(null);
        Row("clear", Camera.current == null);
        Row("clear/view-identity", GL.modelview == Matrix4x4.identity);
        Row("clear/view-kept-second", GL.modelview == secondView);
        Row("clear/target-null", ReferenceEquals(RenderTexture.active, null));
        Exception workerError = null;
        var worker = new Thread(() =>
        {
            try { Camera.SetupCurrent(second); }
            catch (Exception error) { workerError = error; }
        });
        worker.Start();
        worker.Join();
        Row("worker/unity-exception", workerError is UnityException);
        Row("worker/exception-name", workerError?.Message.StartsWith("SetupCurrent can only be called from the main thread.") == true);
        Row("worker/current-null", ReferenceEquals(Camera.current, null));
        Camera.onPreCull += PreCull;
        Camera.onPreRender += PreRender;
        Camera.onPostRender += PostRender;
        visibility.Trace = () =>
        {
            Row("visible/first", Camera.current == first);
            Row("visible/view-second", GL.modelview == second.worldToCameraMatrix);
        };
        first.Render();
        visibility.Trace = null;
        Camera.onPreCull -= PreCull;
        Camera.onPreRender -= PreRender;
        Camera.onPostRender -= PostRender;
        Row("render/current-null", ReferenceEquals(Camera.current, null));
        Camera.SetupCurrent(second);
        first.Render();
        Row("render/restore-second", Camera.current == second);
        CullingControl(first, second, visibility);
        ProjectionControl(first);
        TargetControls(firstTarget, secondTarget);
        var destroyedTarget = new RenderTexture(64, 64, 16);
        destroyedTarget.Create();
        first.targetTexture = destroyedTarget;
        RenderTexture.active = secondTarget;
        DestroyImmediate(destroyedTarget);
        Camera.SetupCurrent(first);
        Row("destroyed-target/camera-current", Camera.current == first);
        Row("destroyed-target/active-null", ReferenceEquals(RenderTexture.active, null));
        first.targetTexture = firstTarget;
        Camera.SetupCurrent(first);
        DestroyImmediate(first);
        Row("destroyed/current-null", ReferenceEquals(Camera.current, null));
        Camera.SetupCurrent(first);
        Row("destroyed/assign-null", ReferenceEquals(Camera.current, null));
        Camera.SetupCurrent(null);
        DestroyImmediate(firstTarget);
        DestroyImmediate(secondTarget);
        Row("complete", true);
        Directory.CreateDirectory(Output);
        File.WriteAllLines(Path.Combine(Output, "values.jsonl"), rows);
        EditorApplication.Exit(0);

        void PreCull(Camera camera)
        {
            if (camera != first) return;
            Row("pre-cull/first", Camera.current == first);
            Camera.SetupCurrent(second);
            Row("pre-cull/set-second", Camera.current == second);
        }

        void PreRender(Camera camera)
        {
            if (camera != first) return;
            Row("pre-render/first", Camera.current == first);
            Camera.SetupCurrent(second);
            Row("pre-render/set-second", Camera.current == second);
        }

        void PostRender(Camera camera)
        {
            if (camera == first) Row("post-render/second", Camera.current == second);
        }
    }

    void CullingControl(Camera first, Camera second, SetupCurrentVisibility visibility)
    {
        var called = false;
        using (var group = new CullingGroup())
        {
            group.targetCamera = first;
            group.SetBoundingSpheres(new[] { new BoundingSphere(Vector3.zero, 1) });
            group.SetBoundingSphereCount(1);
            group.onStateChanged = _ =>
            {
                called = true;
                Camera.SetupCurrent(second);
            };
            visibility.Trace = () =>
            {
                Row("culling/visibility-current", Camera.current == first);
                Row("culling/visibility-selected", Camera.current == second);
                Row("culling/visibility-view", GL.modelview == second.worldToCameraMatrix);
            };
            first.Render();
            visibility.Trace = null;
        }
        Row("culling/group-called", called);
    }

    void TargetControls(RenderTexture first, RenderTexture second)
    {
        var control = new GameObject("Setup Current Controls").AddComponent<Camera>();
        control.enabled = false;
        control.transform.position = new Vector3(0, 0, -7);
        RenderTexture.active = first;
        Camera.SetupCurrent(control);
        Row("target/screen", ReferenceEquals(RenderTexture.active, null));
        first.Create();
        second.Create();
        control.SetTargetBuffers(first.colorBuffer, first.depthBuffer);
        Camera.SetupCurrent(control);
        Row("target/buffer-bound", RenderTexture.active == first);
        Row("target/buffer-null", ReferenceEquals(RenderTexture.active, null));
        var depth = new RenderTexture(64, 64, 24, RenderTextureFormat.Depth);
        depth.Create();
        RenderTexture.active = first;
        GL.Clear(false, true, Color.black);
        RenderTexture.active = second;
        GL.Clear(false, true, Color.black);
        control.SetTargetBuffers(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
        Camera.SetupCurrent(control);
        Row("target/multiple-active-first", RenderTexture.active == first);
        GL.Clear(false, true, Color.green);
        GL.Flush();
        var colors = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        ReadColor(first, "target/multiple-first");
        ReadColor(second, "target/multiple-second");
        DepthControl(first, depth, control, colors);
        DestroyImmediate(colors);
        DestroyImmediate(depth);
        RenderTexture.active = second;
        control.targetTexture = first;
        control.orthographic = true;
        control.orthographicSize = 2;
        control.aspect = 1;
        control.rect = new Rect(0f, 0f, .5f, 1f);
        var sample = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        var material = new Material(Shader.Find("Hidden/Internal-Colored"));
        material.SetInt("_Cull", 0);
        material.SetInt("_ZWrite", 0);
        RenderTexture.active = first;
        GL.Clear(true, true, Color.black);
        RenderTexture.active = second;
        GL.Viewport(new Rect(0, 0, second.width, second.height));
        Camera.SetupCurrent(control);
        material.SetPass(0);
        GL.Begin(GL.TRIANGLES);
        GL.Color(Color.white);
        GL.Vertex3(-1f, -1f, 0);
        GL.Vertex3(1f, -1f, 0);
        GL.Vertex3(0f, 1f, 0);
        GL.End();
        GL.Flush();
        RenderTexture.active = first;
        Row("target/viewport-left", Sample(16));
        Row("target/viewport-center", Sample(32));
        Camera.SetupCurrent(null);
        DestroyImmediate(material);
        DestroyImmediate(sample);
        DestroyImmediate(control.gameObject);

        void ReadColor(RenderTexture texture, string key)
        {
            RenderTexture.active = texture;
            colors.ReadPixels(new Rect(0, 0, 1, 1), 0, 0);
            Row(key, colors.GetPixel(0, 0).g > .9f);
        }

        bool Sample(int x)
        {
            sample.ReadPixels(new Rect(x, 32, 1, 1), 0, 0);
            return sample.GetPixel(0, 0).r > .9f;
        }
    }

    void DepthControl(RenderTexture color, RenderTexture depth, Camera camera, Texture2D sample)
    {
        var material = new Material(Shader.Find("Hidden/Internal-Colored"));
        material.SetInt("_Cull", 0);
        material.SetInt("_ZWrite", 1);
        material.SetInt("_ZTest", (int)UnityEngine.Rendering.CompareFunction.LessEqual);
        camera.orthographic = true;
        camera.aspect = 1;
        camera.orthographicSize = 2;
        RenderTexture.active = color;
        GL.Clear(true, true, Color.black);
        camera.SetTargetBuffers(color.colorBuffer, depth.depthBuffer);
        Camera.SetupCurrent(camera);
        Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer);
        GL.Clear(true, true, Color.black);
        DrawAt(0, Color.black);
        Graphics.SetRenderTarget(color.colorBuffer, color.depthBuffer);
        Camera.SetupCurrent(camera);
        DrawAt(2, Color.white);
        Row("target/separate-depth-occludes", !Lit());
        camera.SetTargetBuffers(color.colorBuffer, color.depthBuffer);
        Graphics.SetRenderTarget(color.colorBuffer, depth.depthBuffer);
        Camera.SetupCurrent(camera);
        DrawAt(2, Color.white);
        Row("target/color-depth-visible", Lit());
        DestroyImmediate(material);

        void DrawAt(float z, Color tint)
        {
            material.SetPass(0);
            GL.Begin(GL.TRIANGLES);
            GL.Color(tint);
            GL.Vertex3(-1, -1, z);
            GL.Vertex3(1, -1, z);
            GL.Vertex3(0, 1, z);
            GL.End();
            GL.Flush();
        }

        bool Lit()
        {
            RenderTexture.active = color;
            sample.ReadPixels(new Rect(32, 32, 1, 1), 0, 0);
            return sample.GetPixel(0, 0).r > .9f;
        }
    }

    void ProjectionControl(Camera camera)
    {
        var saved = RenderTexture.active;
        var previousTarget = camera.targetTexture;
        var capture = new RenderTexture(64, 64, 16);
        var sample = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        var material = new Material(Shader.Find("Hidden/Internal-Colored"));
        material.SetInt("_Cull", 0);
        material.SetInt("_ZWrite", 0);
        camera.orthographic = true;
        camera.aspect = 1;
        capture.Create();
        camera.targetTexture = capture;
        Row("projection/wide-center", DrawsAtSample(2));
        Row("projection/narrow-center", DrawsAtSample(.5f));
        var destroyed = new GameObject("Destroyed Camera Argument").AddComponent<Camera>();
        DestroyImmediate(destroyed.gameObject);
        Row("projection/null-choice", DrawsAtSample(2, () => ClearWith(null, "projection/null")));
        Row("projection/destroyed-choice", DrawsAtSample(2, () => ClearWith(destroyed, "projection/destroyed")));
        camera.targetTexture = previousTarget;
        RenderTexture.active = saved;
        DestroyImmediate(material);
        DestroyImmediate(sample);
        DestroyImmediate(capture);

        void ClearWith(Camera choice, string key)
        {
            Camera.SetupCurrent(choice);
            Row(key + "-target-null", ReferenceEquals(RenderTexture.active, null));
            Row(key + "-camera-null", ReferenceEquals(Camera.current, null));
        }

        bool DrawsAtSample(float size, Action afterSetup = null)
        {
            camera.orthographicSize = size;
            RenderTexture.active = capture;
            GL.Clear(true, true, Color.black);
            RenderTexture.active = saved;
            GL.LoadIdentity();
            GL.LoadProjectionMatrix(Matrix4x4.identity);
            Camera.SetupCurrent(camera);
            if (size == 2 && afterSetup == null)
                Row("projection/bound-camera-target", RenderTexture.active == capture);
            afterSetup?.Invoke();
            RenderTexture.active = capture;
            material.SetPass(0);
            GL.Begin(GL.TRIANGLES);
            GL.Color(Color.white);
            GL.Vertex3(.75f, -.25f, 0);
            GL.Vertex3(1.25f, -.25f, 0);
            GL.Vertex3(1f, .25f, 0);
            GL.End();
            GL.Flush();
            RenderTexture.active = capture;
            sample.ReadPixels(new Rect(48, 32, 1, 1), 0, 0);
            return sample.GetPixel(0, 0).r > .9f;
        }
    }
}

public sealed class SetupCurrentVisibility : MonoBehaviour
{
    public Action Trace;
    void OnWillRenderObject()
    {
        var callback = Trace;
        Trace = null;
        callback?.Invoke();
    }
}
