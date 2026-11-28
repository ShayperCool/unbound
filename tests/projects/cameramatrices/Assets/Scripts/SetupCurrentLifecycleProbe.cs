using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using UnityEngine.Rendering;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;

public sealed class SetupCurrentLifecycleProbe : MonoBehaviour
{
    static string Output => Environment.GetEnvironmentVariable("CAMERA_SETUP_LIFECYCLE_OUT");
    readonly List<string> rows = new List<string>();
    bool destroyed;
    bool observed;
    Camera selected;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(SetupCurrentLifecycleProbe)).AddComponent<SetupCurrentLifecycleProbe>();
    }

    void Row(string key, bool value) =>
        rows.Add("{\"k\":\"" + key + "\",\"v\":" + (value ? "true" : "false") + "}");

    IEnumerator Start()
    {
        selected = new GameObject("Selected during panel repaint").AddComponent<Camera>();
        selected.enabled = false;
        var settings = Instantiate(Resources.Load<PanelSettings>("ProbePanelSettings"));
        var target = new RenderTexture(64, 64, 24);
        settings.targetTexture = target;
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1;
        var document = gameObject.AddComponent<UIDocument>();
        document.panelSettings = settings;
        document.rootVisualElement.Add(new SetupCurrentRepaint(DestroySelected));
        document.rootVisualElement.Add(new SetupCurrentRepaint(ObserveAfterRepaint));
        for (int i = 0; i < 60 && !observed; i++)
        {
            if (!destroyed) Camera.SetupCurrent(selected);
            yield return null;
        }
        Row("panel/observed", observed);
        yield return StandalonePanel();
        var manual = new GameObject("Selected for screenshot").AddComponent<Camera>();
        manual.enabled = false;
        ReadbackControl(manual);
        yield return new WaitForEndOfFrame();
        Camera.SetupCurrent(manual);
        Row("capture/manual-current", Camera.current == manual);
        try
        {
            var screenshot = ScreenCapture.CaptureScreenshotAsTexture(2);
            Row("capture/double-size", screenshot != null && screenshot.width == Screen.width * 2
                && screenshot.height == Screen.height * 2);
            Destroy(screenshot);
        }
        catch (Exception)
        {
            Row("capture/double-size", false);
        }
        Camera.SetupCurrent(null);
        yield return PipelineCapture(manual);
        Destroy(manual.gameObject);
        Destroy(settings);
        Destroy(target);
        Row("complete", true);
        Directory.CreateDirectory(Output);
        File.WriteAllLines(Path.Combine(Output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }

    IEnumerator StandalonePanel()
    {
        var source = new GameObject("Standalone panel");
        var settings = Instantiate(Resources.Load<PanelSettings>("ProbePanelSettings"));
        var rendered = new RenderTexture(64, 64, 16);
        var active = new RenderTexture(64, 64, 16);
        settings.targetTexture = rendered;
        var document = source.AddComponent<UIDocument>();
        document.panelSettings = settings;
        Camera chosen = null;
        bool manual = false, retire = false, seen = false;
        document.rootVisualElement.Add(new SetupCurrentRepaint(() =>
        {
            if (!manual || seen) return;
            Row(retire ? "standalone/destroy-entry-null" : "standalone/live-entry-null",
                ReferenceEquals(Camera.current, null));
            seen = true;
            if (retire) DestroyImmediate(chosen.gameObject);
        }));
        yield return null;
        var panel = typeof(PanelSettings).GetProperty("panel", BindingFlags.Instance | BindingFlags.NonPublic).GetValue(settings);
        var render = panel.GetType().GetMethod("Render", BindingFlags.Public | BindingFlags.Instance);
        chosen = new GameObject("Standalone camera").AddComponent<Camera>();
        chosen.enabled = false;
        Camera.SetupCurrent(chosen);
        RenderTexture.active = active;
        GL.modelview = Matrix4x4.Translate(new Vector3(10, 20, 30));
        manual = true;
        render.Invoke(panel, null);
        Row("standalone/live-callback", seen);
        Row("standalone/live-camera", Camera.current == chosen);
        Row("standalone/live-view", GL.modelview == chosen.worldToCameraMatrix);
        Row("standalone/live-target", RenderTexture.active == active);
        seen = false;
        retire = true;
        render.Invoke(panel, null);
        Row("standalone/destroy-callback", seen);
        Row("standalone/destroy-camera-null", ReferenceEquals(Camera.current, null));
        Row("standalone/destroy-target", RenderTexture.active == active);
        manual = false;
        if (chosen != null) DestroyImmediate(chosen.gameObject);
        Camera.SetupCurrent(null);
        DestroyImmediate(source);
        DestroyImmediate(settings);
        DestroyImmediate(active);
        DestroyImmediate(rendered);
    }

    void ReadbackControl(Camera manual)
    {
        var texture = new Texture2D(1, 1, TextureFormat.RGBAFloat, false);
        var original = Debug.unityLogger.logHandler;
        var logger = new ReadbackLogger(original);
        Debug.unityLogger.logHandler = logger;
        bool nativeDiagnostic = false;
        Application.logMessageReceived += Observe;
        try
        {
            Camera.SetupCurrent(null);
            texture.ReadPixels(new Rect(0, 0, 1, 1), 0, 0, false);
            Row("readback/no-selection-warning", logger.OutsideFrame || nativeDiagnostic);
            logger.OutsideFrame = false;
            nativeDiagnostic = false;
            Camera.SetupCurrent(manual);
            texture.ReadPixels(new Rect(0, 0, 1, 1), 0, 0, false);
            Row("readback/manual-selection-warning", logger.OutsideFrame || nativeDiagnostic);
        }
        finally
        {
            Application.logMessageReceived -= Observe;
            Debug.unityLogger.logHandler = original;
            Camera.SetupCurrent(null);
            DestroyImmediate(texture);
        }

        void Observe(string message, string stack, LogType type)
        {
            if (type == LogType.Error && message.Contains("while not inside drawing frame"))
                nativeDiagnostic = true;
        }
    }

    IEnumerator PipelineCapture(Camera manual)
    {
        var previous = GraphicsSettings.defaultRenderPipeline;
        var asset = ScriptableObject.CreateInstance<SetupCurrentPipelineAsset>();
        var screen = new GameObject("Screen camera for capture").AddComponent<Camera>();
        GraphicsSettings.defaultRenderPipeline = asset;
        yield return null;
        yield return null;
        yield return new WaitForEndOfFrame();
        Row("srp/screen-rendered", asset.Rendered);
        Camera.SetupCurrent(manual);
        var result = ScreenCapture.CaptureScreenshotAsTexture(2);
        Row("srp/capture-size", result != null && result.width == Screen.width * 2
            && result.height == Screen.height * 2);
        Row("srp/selection-restored", Camera.current == manual);
        Camera.SetupCurrent(null);
        GraphicsSettings.defaultRenderPipeline = previous;
        Destroy(result);
        Destroy(screen.gameObject);
        Destroy(asset);
    }

    sealed class ReadbackLogger : ILogHandler
    {
        readonly ILogHandler original;
        internal bool OutsideFrame;

        internal ReadbackLogger(ILogHandler original) => this.original = original;

        public void LogFormat(LogType type, UnityEngine.Object context, string format, params object[] args)
        {
            if (type == LogType.Error && string.Format(format, args).Contains("while not inside drawing frame"))
                OutsideFrame = true;
            original.LogFormat(type, context, format, args);
        }

        public void LogException(Exception exception, UnityEngine.Object context) =>
            original.LogException(exception, context);
    }

    void DestroySelected()
    {
        if (destroyed) return;
        Row("panel/selected-at-start", Camera.current == selected);
        DestroyImmediate(selected.gameObject);
        Row("panel/current-null-after-destroy", ReferenceEquals(Camera.current, null));
        destroyed = true;
    }

    void ObserveAfterRepaint()
    {
        if (!destroyed || observed) return;
        Row("panel/current-null-after-restore", ReferenceEquals(Camera.current, null));
        observed = true;
    }

    sealed class SetupCurrentRepaint : ImmediateModeElement
    {
        readonly Action callback;

        internal SetupCurrentRepaint(Action callback)
        {
            this.callback = callback;
            style.width = 16;
            style.height = 16;
        }

        protected override void ImmediateRepaint() => callback();
    }
}


public sealed class SetupCurrentPipelineAsset : RenderPipelineAsset
{
    internal bool Rendered;

    protected override RenderPipeline CreatePipeline() => new SetupCurrentPipeline(this);

    sealed class SetupCurrentPipeline : RenderPipeline
    {
        readonly SetupCurrentPipelineAsset owner;

        internal SetupCurrentPipeline(SetupCurrentPipelineAsset owner) => this.owner = owner;

        protected override void Render(ScriptableRenderContext context, Camera[] cameras)
        {
            foreach (var camera in cameras)
            {
                context.SetupCameraProperties(camera);
                if (camera.targetTexture == null) owner.Rendered = true;
            }
            context.Submit();
        }
    }
}
