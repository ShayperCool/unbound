using UnityEditor;
using UnityEditor.SceneManagement;

/// <summary><c>-executeMethod ProbeRunner.Record</c> plays the probe scene so
/// <see cref="VideoUrpProbe"/> records URP camera-plane VideoPlayer outputs.</summary>
public static class ProbeRunner
{
    public static void Record()
    {
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        PlayModeWindow.SetCustomRenderingResolution(320, 180, "VideoUrpProbe");
        EditorApplication.EnterPlaymode();
    }
}
