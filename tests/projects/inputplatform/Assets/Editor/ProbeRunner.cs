using System;
using System.IO;
using System.Reflection;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>
/// Records the probe in a windowed Editor (an X server of its own, the GPU through VirtualGL):
/// with <c>INPUTPLATFORM_OUT</c> set, the Editor opens the probe scene at a 64x32 game view,
/// enters Play mode and quits when <see cref="InputPlatformProbe"/> has written its record (nonzero on
/// failure). A watchdog quits with code 4 when Play mode does not finish in time.
/// </summary>
[InitializeOnLoad]
public static class ProbeRunner
{
    const double WatchdogSeconds = 600;

    /// <summary>Opens the probe scene and enters Play mode for macOS windowed clipboard recording.</summary>
    public static void RecordMacClipboardWindowed()
    {
        PlayerSettings.runInBackground = true;
        Application.runInBackground = true;
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        PlayModeWindow.SetViewType(PlayModeWindow.PlayModeViewTypes.GameView);
        PlayModeWindow.SetCustomRenderingResolution(640, 360, "InputPlatformProbe");
        PlayModeWindow.SetPlayModeFocused(true);
        EditorApplication.isPaused = false;
        EditorApplication.EnterPlaymode();
    }

    /// <summary>Runs the clipboard probe synchronously in batchmode (-batchmode -nographics -executeMethod).</summary>
    public static void RecordMacClipboardBatch()
    {
        string output = Environment.GetEnvironmentVariable("INPUTPLATFORM_OUT");
        if (string.IsNullOrEmpty(output))
        {
            Debug.LogError("INPUTPLATFORM_OUT is not set");
            EditorApplication.Exit(2);
            return;
        }
        try
        {
            InputPlatformProbe.RunClipboardBatch(output);
            EditorApplication.Exit(0);
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.Exit(1);
        }
    }

    /// <summary>Opens the probe scene and enters Play mode for macOS windowed warp recording.</summary>
    public static void RecordMacWarpWindowed()
    {
        PlayerSettings.runInBackground = true;
        Application.runInBackground = true;
        EditorSettings.asyncShaderCompilation = false;
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        PlayModeWindow.SetViewType(PlayModeWindow.PlayModeViewTypes.GameView);
        PlayModeWindow.SetCustomRenderingResolution(640, 360, "InputPlatformProbe");
        PlayModeWindow.SetPlayModeFocused(true);
        EditorApplication.isPaused = false;
        EditorApplication.EnterPlaymode();
    }

    /// <summary>Makes the probe's empty scene (batchmode, -quit).</summary>
    public static void Create()
    {
        Directory.CreateDirectory("Assets/Scenes");
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        EditorSceneManager.SaveScene(scene, "Assets/Scenes/Probe.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Scenes/Probe.unity", true) };
        AssetDatabase.SaveAssets();
    }

    static ProbeRunner()
    {
        string output = Environment.GetEnvironmentVariable("INPUTPLATFORM_OUT");
        // Unbound runs the probe by itself and quits through EditorApplication.Exit.
        bool unbound = typeof(Camera).Assembly.GetType("Unbound.Runtime.FrameBuilder") != null;
        if (output == null || Application.isBatchMode || unbound) return;
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_CLIPBOARD_ONLY") == "1") return;
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_MAC_WARP") == "1") return;
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_MAC_WARP_HOST_VERIFY") == "1") return;
        if (Environment.GetEnvironmentVariable("INPUTPLATFORM_LINUX_WARP_STANDALONE") == "1") return;
        if (SessionState.GetBool("InputPlatformProbe.finished", false))
        {
            if (!EditorApplication.isPlayingOrWillChangePlaymode)
                EditorApplication.delayCall += () => EditorApplication.Exit(SessionState.GetInt("InputPlatformProbe.code", 5));
            return;
        }
        if (EditorApplication.isPlaying)
        {
            double start = EditorApplication.timeSinceStartup;
            EditorApplication.update += () =>
            {
                if (EditorApplication.timeSinceStartup - start < WatchdogSeconds) return;
                File.WriteAllText(Path.Combine(output, "watchdog.txt"), "Play mode did not finish\n");
                EditorApplication.Exit(4);
            };
            InputPlatformProbe.finished = code =>
            {
                // Quit from Edit mode: the Editor does not always quit from inside Play mode.
                SessionState.SetBool("InputPlatformProbe.finished", true);
                SessionState.SetInt("InputPlatformProbe.code", code);
                EditorApplication.playModeStateChanged += state =>
                {
                    if (state == PlayModeStateChange.EnteredEditMode) EditorApplication.Exit(code);
                };
                EditorApplication.ExitPlaymode();
            };
            return;
        }
        if (!EditorApplication.isPlayingOrWillChangePlaymode && !SessionState.GetBool("InputPlatformProbe.started", false))
            EditorApplication.delayCall += Begin;
    }

    static void Begin()
    {
        SessionState.SetBool("InputPlatformProbe.started", true);
        bool linuxWarp = Environment.GetEnvironmentVariable("INPUTPLATFORM_LINUX_WARP") == "1";
        if (linuxWarp)
        {
            var containerType = typeof(EditorWindow).Assembly.GetType("UnityEditor.ContainerWindow");
            foreach (var container in Resources.FindObjectsOfTypeAll(containerType))
            {
                var showMode = containerType.GetProperty("showMode", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
                if (showMode != null && Convert.ToInt32(showMode.GetValue(container)) != 4) continue;
                containerType.GetProperty("position", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)
                    .SetValue(container, new Rect(0, 0, 1400, 860));
            }
        }
        int ticks = 0;
        EditorApplication.CallbackFunction wait = null;
        wait = () =>
        {
            if (++ticks < 30) return;
            EditorApplication.update -= wait;
            try
            {
                EditorSettings.asyncShaderCompilation = false;
                EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
                PlayModeWindow.SetCustomRenderingResolution(640, 360, "InputPlatformProbe");
                PlayModeWindow.SetPlayModeFocused(true);
                if (linuxWarp)
                {
                    var gvType = typeof(EditorWindow).Assembly.GetType("UnityEditor.GameView");
                    var gameView = EditorWindow.GetWindow(gvType);
                    gameView.maximized = true;
                    var snapZoom = gvType.GetMethod("SnapZoom", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
                    snapZoom?.Invoke(gameView, new object[] { 1.0f });
                }
                Debug.Log("[inputplatform] entering Play mode");
                EditorApplication.EnterPlaymode();
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                EditorApplication.Exit(6);
            }
        };
        EditorApplication.update += wait;
    }
}
