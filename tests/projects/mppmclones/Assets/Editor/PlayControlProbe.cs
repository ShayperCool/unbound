using System;
using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
internal static class PlayControlProbe
{
    const string Scene = "Assets/Scenes/Probe.unity";
    const string AdditiveScene = "Assets/Scenes/RestoreControl.unity";
    static readonly string Output = Environment.GetEnvironmentVariable("EDITOR_PLAY_CONTROL_PROBE");
    static readonly bool Lifecycle = Environment.GetEnvironmentVariable("EDITOR_PLAY_LIFECYCLE_CONTROL") == "1";
    static int s_Phase;
    static int s_Frame;
    static int s_Ticks;
    static int s_DupOpening;
    static int s_DupOpened;
    static DateTime s_Start;
    static readonly System.Collections.Generic.List<string> s_LoadedModes = new System.Collections.Generic.List<string>();

    static PlayControlProbe()
    {
        if (string.IsNullOrEmpty(Output)) return;
        s_Start = DateTime.UtcNow;
        EditorApplication.update += Tick;
        if (Lifecycle)
        {
            SceneManager.sceneLoaded += (scene, mode) =>
            {
                if (s_Phase == 1) s_LoadedModes.Add(scene.name + ":" + (int)mode);
            };
            EditorSceneManager.sceneOpening += (path, mode) =>
            {
                if (mode == OpenSceneMode.Additive && path == AdditiveScene) s_DupOpening++;
            };
            EditorSceneManager.sceneOpened += (scene, mode) =>
            {
                if (mode == OpenSceneMode.Additive && scene.path == AdditiveScene) s_DupOpened++;
            };
        }
        EditorApplication.pauseStateChanged += state =>
        {
            Write("pause.event", state + "/" + EditorApplication.isPlaying);
            if (s_Phase == 4 && state == PauseState.Unpaused)
                Write("stop.unpause.scene", SceneManager.GetActiveScene().name);
        };
        EditorApplication.playModeStateChanged += state =>
        {
            Write("play.event", state);
            if (Lifecycle && state == PlayModeStateChange.ExitingEditMode)
            {
                var first = EditorSceneManager.OpenScene(AdditiveScene, OpenSceneMode.Additive);
                var dup = EditorSceneManager.OpenScene(AdditiveScene, OpenSceneMode.Additive);
                Write("edit.dup.count", SceneManager.sceneCount);
                Write("edit.dup.sameHandle", dup.handle == first.handle);
                Write("edit.dup.openingCount", s_DupOpening);
                Write("edit.dup.openedCount", s_DupOpened);
            }
        };
    }

    static void Write(string key, object value) => File.AppendAllText(Output, key + "=" + value + "\n");

    static void Tick()
    {
        try
        {
            if ((DateTime.UtcNow - s_Start).TotalSeconds > 90)
                throw new TimeoutException("phase " + s_Phase);
            if (EditorApplication.isUpdating || EditorApplication.isCompiling) return;
            switch (s_Phase)
            {
                case 0:
                    s_Phase = 1;
                    EditorSettings.enterPlayModeOptionsEnabled = true;
                    EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                    EditorSceneManager.OpenScene(Scene);
                    Write("edit.initial.scene", SceneManager.GetActiveScene().path);
                    Write("edit.initial.pause", EditorApplication.isPaused);
                    EditorApplication.isPaused = true;
                    Write("edit.paused", EditorApplication.isPaused);
                    EditorApplication.isPaused = true;
                    EditorApplication.isPaused = false;
                    EditorApplication.Step();
                    Write("edit.step.pause", EditorApplication.isPaused);
                    EditorApplication.EnterPlaymode();
                    break;
                case 1 when EditorApplication.isPlaying && Time.frameCount > 3:
                    s_Phase = 2;
                    Write("play.initial.pause", EditorApplication.isPaused);
                    if (Lifecycle)
                    {
                        var control = UnityEngine.Object.FindFirstObjectByType<MppmLifecycleProbe>();
                        Write("play.awoke", control != null && control.AwokeInPlay);
                        Write("play.pipeline", MppmLifecycleProbe.SceneLoadPipelineTag);
                        Write("play.initializers", MppmLifecycleProbe.Initializers);
                        Write("play.initializersAtAwake", control?.InitializersAtAwake);
                        Write("play.additive.loaded", SceneManager.GetSceneByPath(AdditiveScene).isLoaded);
                        Write("play.sceneLoaded", string.Join(",", s_LoadedModes));
                    }
                    EditorApplication.isPaused = true;
                    s_Frame = Time.frameCount;
                    break;
                case 2 when ++s_Ticks == 4:
                    s_Phase = 3;
                    Write("play.quiet.frames", Time.frameCount - s_Frame);
                    EditorApplication.Step();
                    Write("play.step.immediate.frames", Time.frameCount - s_Frame);
                    Write("play.step.immediate.pause", EditorApplication.isPaused);
                    break;
                case 3 when Time.frameCount != s_Frame:
                    s_Phase = 4;
                    Write("play.step.settled.frames", Time.frameCount - s_Frame);
                    Write("play.step.settled.pause", EditorApplication.isPaused);
                    var playOnlyScene = SceneManager.CreateScene("PlayOnlyControl");
                    SceneManager.SetActiveScene(playOnlyScene);
                    Write("stop.outgoing.scene", SceneManager.GetActiveScene().name);
                    EditorApplication.ExitPlaymode();
                    break;
                case 4 when !EditorApplication.isPlaying:
                    s_Phase = 5;
                    Write("stopped.scene", SceneManager.GetActiveScene().path);
                    Write("stopped.pause", EditorApplication.isPaused);
                    if (Lifecycle) Write("stop.additive.restored", SceneManager.GetSceneByPath(AdditiveScene).isLoaded);
                    Write("complete", true);
                    EditorApplication.Exit(0);
                    break;
            }
        }
        catch (Exception error)
        {
            s_Phase = 6;
            Write("error", error.ToString().Replace('\n', ' '));
            EditorApplication.Exit(2);
        }
    }
}
