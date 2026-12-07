using UnityEditor;
using UnityEditor.SceneManagement;

/// <summary>Plays the probe scene (TerrainInstancedProbe records and exits).</summary>
public static class ProbeRunner
{
    public static void Record()
    {
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        PlayModeWindow.SetCustomRenderingResolution(320, 180, "TerrainInstancedProbe");
        EditorApplication.EnterPlaymode();
    }
}
