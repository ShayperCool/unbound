using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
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
        var manual = new GameObject("Selected for screenshot").AddComponent<Camera>();
        manual.enabled = false;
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
        Destroy(manual.gameObject);
        Destroy(settings);
        Destroy(target);
        Row("complete", true);
        Directory.CreateDirectory(Output);
        File.WriteAllLines(Path.Combine(Output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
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
