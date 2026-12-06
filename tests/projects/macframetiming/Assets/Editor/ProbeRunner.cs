using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class ProbeRunner
{
    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        foreach (var view in Resources.FindObjectsOfTypeAll<SceneView>()) view.Close();
        PlayModeWindow.SetViewType(PlayModeWindow.PlayModeViewTypes.GameView);
        PlayModeWindow.SetCustomRenderingResolution(320, 240, "probe");
        EditorApplication.EnterPlaymode();
    }
}
