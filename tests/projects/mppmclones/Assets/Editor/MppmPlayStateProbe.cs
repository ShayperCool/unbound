using System;
using System.IO;
using System.Linq;
using System.Reflection;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
internal static class MppmPlayStateProbe
{
    const string ScenePath = "Assets/Scenes/Probe.unity";
    const string AdditiveScenePath = "Assets/Scenes/RestoreControl.unity";
    static readonly string Root = Environment.GetEnvironmentVariable("MPPM_PLAYSTATE_OUT");
    static readonly bool IsClone = Environment.GetCommandLineArgs().Contains("--virtual-project-clone");
    static string Role => IsClone ? "clone" : "main";
    static DateTime s_Started;
    static DateTime s_PauseSyncAt;
    static int s_PauseSyncTicks;
    static int s_Phase;
    static int s_Frame;
    static bool s_OpenedEditSetup;
    static bool s_UnpausedAtStop;
    static bool s_FirstStopObserved;
    static readonly System.Collections.Generic.List<string> s_FirstPlaySceneLoaded = new System.Collections.Generic.List<string>();

    static MppmPlayStateProbe()
    {
        if (string.IsNullOrEmpty(Root)) return;
        s_Started = DateTime.UtcNow;
        EditorApplication.update += Tick;
        EditorApplication.pauseStateChanged += ObservePause;
        EditorApplication.playModeStateChanged += ObservePlayState;
        if (IsClone)
            SceneManager.sceneLoaded += (scene, mode) =>
            {
                if (!s_FirstStopObserved && !Seen("clone", "playing"))
                    s_FirstPlaySceneLoaded.Add(scene.name + ":" + (int)mode);
            };
    }

    static void ObservePause(PauseState state)
    {
        if (state != PauseState.Unpaused || s_FirstStopObserved || !Seen("main", "stop_requested")) return;
        s_UnpausedAtStop = true;
        Record("stop.unpause.scene", SceneManager.GetActiveScene().name);
        Record("stop.unpause.playing", EditorApplication.isPlaying ? "true" : "false");
    }

    static void ObservePlayState(PlayModeStateChange state)
    {
        if (!s_OpenedEditSetup && state == PlayModeStateChange.ExitingEditMode)
        {
            s_OpenedEditSetup = true;
            EditorSceneManager.OpenScene(AdditiveScenePath, OpenSceneMode.Additive);
        }
        if (state != PlayModeStateChange.EnteredEditMode || s_FirstStopObserved || !Seen("main", "stop_requested")) return;
        s_FirstStopObserved = true;
        Record("stop.edit.hadUnpaused", s_UnpausedAtStop ? "true" : "false");
    }

    static string Marker(string role, string phase) => Path.Combine(Root, role + "." + phase);
    static bool Seen(string role, string phase) => File.Exists(Marker(role, phase));

    static void Record(string key, string value) =>
        File.AppendAllText(Path.Combine(Root, Role + ".txt"), key + "=" + value + "\n");

    static void Mark(string phase)
    {
        File.WriteAllText(Marker(Role, phase), "done");
        s_Phase++;
    }

    static void State(string phase)
    {
        Record(phase + ".playing", EditorApplication.isPlaying ? "true" : "false");
        Record(phase + ".paused", EditorApplication.isPaused ? "true" : "false");
        Record(phase + ".scene", SceneManager.GetActiveScene().path);
    }

    static void PlayEntry()
    {
        var control = UnityEngine.Object.FindFirstObjectByType<MppmLifecycleProbe>();
        Record("play.awoke", control != null && control.AwokeInPlay ? "true" : "false");
        Record("play.pipeline", MppmLifecycleProbe.SceneLoadPipelineTag ?? "");
        Record("play.initializers", MppmLifecycleProbe.Initializers.ToString());
        Record("play.initializersAtAwake", control?.InitializersAtAwake.ToString() ?? "");
        if (IsClone)
        {
            Record("play.additive.loaded", SceneManager.GetSceneByPath(AdditiveScenePath).isLoaded ? "true" : "false");
            Record("play.sceneLoaded", string.Join(",", s_FirstPlaySceneLoaded));
        }
    }

    static void Tick()
    {
        try
        {
            if ((DateTime.UtcNow - s_Started).TotalSeconds > 170)
                throw new TimeoutException(Role + " timed out at phase " + s_Phase);
            if (EditorApplication.isUpdating || EditorApplication.isCompiling) return;
            int phase = s_Phase;
            if (IsClone) CloneTick();
            else MainTick();
            if (phase == s_Phase) System.Threading.Thread.Sleep(2);
        }
        catch (Exception error)
        {
            EditorApplication.update -= Tick;
            Record("error", error.ToString().Replace('\n', ' '));
            EditorApplication.Exit(2);
        }
    }

    static void MainTick()
    {
        switch (s_Phase)
        {
            case 0:
                if (!EditorApplication.isPlaying)
                {
                    EditorSceneManager.OpenScene(ScenePath);
                    ActivatePlayerTwo();
                }
                s_Phase++;
                break;
            case 1 when Seen("clone", "ready"):
                s_Phase++;
                if (!EditorApplication.isPlaying) EditorApplication.EnterPlaymode();
                break;
            case 2 when EditorApplication.isPlaying && Seen("clone", "playing"):
                State("playing");
                PlayEntry();
                EditorApplication.isPaused = true;
                Mark("pause_requested");
                break;
            case 3 when EditorApplication.isPaused && Seen("clone", "paused"):
                State("paused");
                s_Frame = Time.frameCount;
                Mark("step_one_requested");
                EditorApplication.Step();
                break;
            case 4 when Seen("clone", "step_one"):
                Record("step_one.frames", (Time.frameCount - s_Frame).ToString());
                s_Frame = Time.frameCount;
                Mark("step_two_requested");
                EditorApplication.Step();
                break;
            case 5 when Seen("clone", "step_two"):
                Record("step_two.frames", (Time.frameCount - s_Frame).ToString());
                EditorApplication.isPaused = false;
                Mark("resume_requested");
                break;
            case 6 when !EditorApplication.isPaused && Seen("clone", "resumed"):
                State("resumed");
                EditorApplication.isPaused = true;
                Mark("pause_again_requested");
                break;
            case 7 when EditorApplication.isPaused && Seen("clone", "paused_again"):
                // Let one more Editor update dispatch the clone's PlayerPausedOnCloneMessage before stopping.
                s_Phase++;
                break;
            case 8 when EditorApplication.isPaused:
                State("paused_again");
                SwitchToPlayOnlyScene();
                Mark("stop_requested");
                EditorApplication.ExitPlaymode();
                break;
            case 9 when !EditorApplication.isPlaying && Seen("clone", "stopped"):
                State("stopped");
                Record("stop.additive.restored", SceneManager.GetSceneByPath(AdditiveScenePath).isLoaded ? "true" : "false");
                Mark("second_play_requested");
                EditorApplication.EnterPlaymode();
                break;
            case 10 when EditorApplication.isPlaying && Seen("clone", "second_playing"):
                State("second_playing");
                Mark("second_stop_requested");
                EditorApplication.ExitPlaymode();
                break;
            case 11 when !EditorApplication.isPlaying && Seen("clone", "second_stopped"):
                State("second_stopped");
                Record("complete", "true");
                EditorApplication.update -= Tick;
                EditorApplication.Exit(0);
                break;
        }
    }

    static void CloneTick()
    {
        switch (s_Phase)
        {
            case 0:
                Record("initial.playing", EditorApplication.isPlaying ? "true" : "false");
                Mark("ready");
                break;
            case 1 when EditorApplication.isPlaying:
                State("playing");
                PlayEntry();
                Mark("playing");
                break;
            case 2 when EditorApplication.isPaused && Seen("main", "pause_requested"):
                State("paused");
                s_Frame = Time.frameCount;
                Mark("paused");
                break;
            case 3 when Seen("main", "step_one_requested") && Time.frameCount != s_Frame:
                Record("step_one.frames", (Time.frameCount - s_Frame).ToString());
                s_Frame = Time.frameCount;
                Mark("step_one");
                break;
            case 4 when Seen("main", "step_two_requested") && Time.frameCount != s_Frame:
                Record("step_two.frames", (Time.frameCount - s_Frame).ToString());
                Mark("step_two");
                break;
            case 5 when EditorApplication.isPlaying && !EditorApplication.isPaused && Seen("main", "resume_requested"):
                State("resumed");
                Mark("resumed");
                break;
            case 6 when EditorApplication.isPaused && Seen("main", "pause_again_requested"):
                State("paused_again");
                SwitchToPlayOnlyScene();
                // Wait past the next Editor update so ChannelClient flushes PlayerPausedOnCloneMessage
                // before the file marker tells main to exit Play mode.
                s_PauseSyncTicks = 0;
                s_PauseSyncAt = DateTime.UtcNow;
                s_Phase++;
                break;
            case 7:
                s_PauseSyncTicks++;
                if (s_PauseSyncTicks >= 2 && (DateTime.UtcNow - s_PauseSyncAt).TotalSeconds >= 0.1)
                    Mark("paused_again");
                break;
            case 8 when !EditorApplication.isPlaying && Seen("main", "stop_requested"):
                State("stopped");
                Mark("stopped");
                break;
            case 9 when EditorApplication.isPlaying && Seen("main", "second_play_requested"):
                State("second_playing");
                Mark("second_playing");
                break;
            case 10 when !EditorApplication.isPlaying && Seen("main", "second_stop_requested"):
                State("second_stopped");
                Record("complete", "true");
                EditorApplication.update -= Tick;
                Mark("second_stopped");
                break;
        }
    }

    static void SwitchToPlayOnlyScene()
    {
        var scene = SceneManager.CreateScene("PlayOnlyControl");
        SceneManager.SetActiveScene(scene);
        Record("stop.outgoing.scene", SceneManager.GetActiveScene().name);
    }

    static void ActivatePlayerTwo()
    {
        const string typeName = "Unity.Multiplayer.Playmode.Workflow.Editor.MultiplayerPlaymode";
        const BindingFlags allStatic = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
        const BindingFlags allInstance = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;
        var type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(assembly => assembly.GetType(typeName)).First(found => found != null);
        var players = (Array)type.GetProperty("Players", allStatic).GetValue(null);
        var player = players.GetValue(1);
        var activate = player.GetType().GetMethods(allInstance)
            .Single(method => method.Name == "Activate" && method.GetParameters().Length == 2);
        var args = new object[] { null, null };
        if (!(bool)activate.Invoke(player, args))
            throw new InvalidOperationException("Player 2 did not activate: " + args[0]);
    }
}
