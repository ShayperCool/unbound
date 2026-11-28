using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
internal static class MppmEditEntryProbe
{
    const string Scene = "Assets/Scenes/Probe.unity";
    const string Pipeline = "Assets/PipelineControl.asset";
    const string UnsavedObject = "UnsavedEdit";
    static readonly string Mode = Environment.GetEnvironmentVariable("MPPM_EDIT_ENTRY_MODE");
    static readonly string Output = Environment.GetEnvironmentVariable("MPPM_EDIT_ENTRY_OUT");
    static DateTime s_Start;
    static bool s_ExitingEdit;
    static bool s_Requested;
    static bool s_StopRequested;

    static MppmEditEntryProbe()
    {
        if (string.IsNullOrEmpty(Output)) return;
        if (Mode == "dirty" && Environment.GetCommandLineArgs().Contains("--virtual-project-clone")) return;
        s_Start = DateTime.UtcNow;
        EditorApplication.playModeStateChanged += OnPlayModeChanged;
        EditorApplication.update += Tick;
    }

    static void OnPlayModeChanged(PlayModeStateChange state)
    {
        if (state != PlayModeStateChange.ExitingEditMode) return;
        s_ExitingEdit = true;
        if (Mode == "missing")
            File.Move(Path.Combine(Application.dataPath, "Scenes/Probe.unity"), Output + ".scene");
        if (Mode == "dirty")
        {
            _ = new GameObject(UnsavedObject);
            EditorSceneManager.MarkSceneDirty(SceneManager.GetActiveScene());
        }
    }

    static void Write(string key, object value) =>
        File.AppendAllText(Output, key + "=" + value + "\n");

    static void Finish(int code)
    {
        EditorApplication.update -= Tick;
        EditorApplication.playModeStateChanged -= OnPlayModeChanged;
        EditorApplication.Exit(code);
    }

    static void Tick()
    {
        try
        {
            if ((DateTime.UtcNow - s_Start).TotalSeconds > 90)
                throw new TimeoutException(Mode);
            if (EditorApplication.isUpdating || EditorApplication.isCompiling) return;
            switch (Mode)
            {
                case "pipeline":
                    _ = AssetDatabase.LoadAssetAtPath<MppmPipelineControl>(Pipeline);
                    Write("pipeline.firstEnable.playing", MppmPipelineControl.PlayingOnFirstEnable);
                    Write("pipeline.editor.playing", EditorApplication.isPlaying);
                    break;
                case "missing":
                    if (!s_Requested)
                    {
                        s_Requested = true;
                        EditorApplication.EnterPlaymode();
                        return;
                    }
                    if (!s_ExitingEdit) return;
                    Write("missing.playing", EditorApplication.isPlaying);
                    Write("missing.scene", SceneManager.GetActiveScene().path);
                    Write("missing.sceneObject", UnityEngine.Object.FindFirstObjectByType<MppmLifecycleProbe>() != null);
                    break;
                case "dirty":
                    if (!s_Requested)
                    {
                        s_Requested = true;
                        if (!EditorApplication.isPlaying)
                        {
                            EditorSceneManager.OpenScene(Scene);
                            EditorApplication.EnterPlaymode();
                            return;
                        }
                    }
                    bool checkStop = Environment.GetEnvironmentVariable("MPPM_EDIT_ENTRY_CHECK_STOP") == "1";
                    if (!s_StopRequested)
                    {
                        if (!EditorApplication.isPlaying) return;
                        Write("dirty.playing", EditorApplication.isPlaying);
                        Write("dirty.sceneObject", GameObject.Find(UnsavedObject) != null);
                        if (checkStop)
                        {
                            s_StopRequested = true;
                            EditorApplication.ExitPlaymode();
                            return;
                        }
                    }
                    if (checkStop)
                    {
                        Write("dirty.afterStopRequest.playing", EditorApplication.isPlaying);
                        Write("dirty.afterStopRequest.sceneObject", GameObject.Find(UnsavedObject) != null);
                    }
                    break;
                default:
                    throw new InvalidOperationException("Unknown control " + Mode);
            }
            Write("complete", true);
            Finish(0);
        }
        catch (Exception exception)
        {
            Write("error", exception.ToString().Replace('\n', ' '));
            Finish(2);
        }
    }
}
