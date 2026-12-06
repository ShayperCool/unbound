using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class ProbeRunner
{
    public static void RecordBatch()
    {
        string output = Environment.GetEnvironmentVariable("MAC_IME_OUT");
        if (string.IsNullOrEmpty(output))
        {
            Debug.LogError("MAC_IME_OUT is not set");
            EditorApplication.Exit(2);
            return;
        }
        try
        {
            MacImeProbe.RunBatch(output);
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    public static void RecordWindowed()
    {
        PlayerSettings.runInBackground = true;
        Application.runInBackground = true;
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        PlayModeWindow.SetViewType(PlayModeWindow.PlayModeViewTypes.GameView);
        PlayModeWindow.SetCustomRenderingResolution(640, 360, "MacImeProbe");
        PlayModeWindow.SetPlayModeFocused(true);
        EditorApplication.playModeStateChanged += state =>
        {
            if (state == PlayModeStateChange.EnteredPlayMode)
                PlayModeWindow.SetPlayModeFocused(true);
        };
        EditorApplication.isPaused = false;
        EditorApplication.EnterPlaymode();
    }
}
