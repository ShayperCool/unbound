using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
using UnityEditorInternal;
using UnityEngine;

/// <summary>
/// EditorUtility.RequestScriptReload, InternalEditorUtility.RequestScriptReload, and
/// InternalEditorUtility.IsScriptReloadRequested in Play mode: initial state, worker-thread checks,
/// direct reload without compilation, deprecated alias, nested LockReloadAssemblies /
/// UnlockReloadAssemblies deferral, AssetDatabase.StartAssetEditing cancellation, and interaction
/// with CompilationPipeline.RequestScriptCompilation.
/// </summary>
[InitializeOnLoad]
public static class ScriptReloadProbe
{
    const string Variable = "SCRIPT_RELOAD_OUT";
    const int Settle = 20;
    const double WaitSeconds = 10.0;
    const double ShortWaitSeconds = 1.5;

    static string Out => Environment.GetEnvironmentVariable(Variable);
    static string EventLog => Path.Combine(Out, "events.log");
    static string StateFile => Path.Combine(Out, "state.txt");
    static string FactsFile => Path.Combine(Out, "facts.log");

    static readonly MethodInfo s_IsScriptReloadRequested =
        typeof(InternalEditorUtility).GetMethod("IsScriptReloadRequested", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
    static readonly MethodInfo s_CanReloadAssemblies =
        typeof(EditorApplication).GetMethod("CanReloadAssemblies", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);

    static int s_Wait;
    static int s_PhaseTicks;
    static int s_BeforeCount;
    static double s_PhaseStart;
    static int s_SubPhase;
    static readonly List<string> s_CapturedLogs = new List<string>();
    static bool s_CapturingLogs;

    static ScriptReloadProbe()
    {
        if (string.IsNullOrEmpty(Out)) return;
        Directory.CreateDirectory(Out);
        LogEvent("initializeOnLoad");
        CompilationPipeline.compilationStarted += _ => LogEvent("compilationStarted");
        CompilationPipeline.compilationFinished += _ => LogEvent("compilationFinished");
#pragma warning disable 618
        CompilationPipeline.assemblyCompilationStarted += _ => LogEvent("assemblyCompilationStarted");
#pragma warning restore 618
        CompilationPipeline.assemblyCompilationFinished += (_, __) => LogEvent("assemblyCompilationFinished");
        CompilationPipeline.assemblyCompilationNotRequired += _ => LogEvent("notRequired");
        AssemblyReloadEvents.beforeAssemblyReload += () =>
        {
            s_BeforeCount++;
            LogEvent("beforeAssemblyReload");
        };
        AssemblyReloadEvents.afterAssemblyReload += () => LogEvent("afterAssemblyReload");
        EditorApplication.playModeStateChanged += state => LogEvent("playMode:" + state);
        Application.logMessageReceived += OnLog;
        EditorApplication.update += Tick;
    }

    static void OnLog(string condition, string stackTrace, LogType type)
    {
        if (!s_CapturingLogs) return;
        if (type == LogType.Warning || type == LogType.Error || type == LogType.Assert || type == LogType.Exception)
            s_CapturedLogs.Add(type + ":" + condition.Replace("\r", "").Replace("\n", "\\n"));
    }

    [UnityEditor.Callbacks.DidReloadScripts]
    static void Reloaded()
    {
        if (!string.IsNullOrEmpty(Out)) LogEvent("didReloadScripts");
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static bool IsReloadRequested() => (bool)s_IsScriptReloadRequested.Invoke(null, null);
    static bool CanReload() => (bool)s_CanReloadAssemblies.Invoke(null, null);

    static void LogEvent(string line) => File.AppendAllText(EventLog, line.Replace("\n", "\\n") + "\n");
    static void PutFact(string key, string value) => File.AppendAllText(FactsFile, key + "\t" + value.Replace("\r", "").Replace("\n", "\\n") + "\n");

    static int Step
    {
        get => File.Exists(StateFile) ? int.Parse(File.ReadAllText(StateFile)) : 0;
        set => File.WriteAllText(StateFile, value.ToString());
    }

    static string RunOnWorker(Action action)
    {
        string result = "ok";
        var t = new Thread(() =>
        {
            try
            {
                action();
            }
            catch (TargetInvocationException tie) when (tie.InnerException != null)
            {
                result = tie.InnerException.GetType().FullName + ": " + tie.InnerException.Message;
            }
            catch (Exception ex)
            {
                result = ex.GetType().FullName + ": " + ex.Message;
            }
        });
        t.Start();
        t.Join();
        return result;
    }

    static bool HasReloadFinishedInRound(int round)
    {
        var lines = File.ReadAllLines(EventLog);
        int begin = Array.LastIndexOf(lines, "round " + round);
        if (begin < 0) return false;
        return lines.Skip(begin + 1).Any(l => l == "afterAssemblyReload");
    }

    static void Tick()
    {
        if (!EditorApplication.isPlaying) return;
        int step = Step;
        if (step >= 99) return;

        // Step 0: settle, record initial & worker checks, then start Round 1 (EditorUtility.RequestScriptReload).
        if (step == 0)
        {
            if (++s_Wait < Settle) return;
            s_Wait = 0;

            PutFact("initial.requested", IsReloadRequested().ToString());
            PutFact("initial.canReload", CanReload().ToString());

            PutFact("worker.requestScriptReload", RunOnWorker(() => EditorUtility.RequestScriptReload()));
            PutFact("worker.requestScriptReload.afterRequested", IsReloadRequested().ToString());
            PutFact("worker.isScriptReloadRequested", RunOnWorker(() => IsReloadRequested()));

            Step = 1;
            LogEvent("round 1");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            int before = s_BeforeCount;
            EditorUtility.RequestScriptReload();
            PutFact("round1.immediateRequested", IsReloadRequested().ToString());
            PutFact("round1.immediateCompiling", EditorApplication.isCompiling.ToString());
            PutFact("round1.immediateBeforeCount", (s_BeforeCount - before).ToString());
            return;
        }

        // Step 1: wait for Round 1 reload, then start Round 2 (InternalEditorUtility.RequestScriptReload).
        if (step == 1)
        {
            if (!HasReloadFinishedInRound(1) && EditorApplication.timeSinceStartup - s_PhaseStart < WaitSeconds) return;
            if (++s_Wait < Settle) return;
            s_Wait = 0;
            PutFact("round1.afterRequested", IsReloadRequested().ToString());

            Step = 2;
            LogEvent("round 2");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            int before = s_BeforeCount;
#pragma warning disable 618
            InternalEditorUtility.RequestScriptReload();
#pragma warning restore 618
            PutFact("round2.immediateRequested", IsReloadRequested().ToString());
            PutFact("round2.immediateBeforeCount", (s_BeforeCount - before).ToString());
            return;
        }

        // Step 2: wait for Round 2 reload, then start Round 3 (nested LockReloadAssemblies).
        if (step == 2)
        {
            if (!HasReloadFinishedInRound(2) && EditorApplication.timeSinceStartup - s_PhaseStart < WaitSeconds) return;
            if (++s_Wait < Settle) return;
            s_Wait = 0;
            PutFact("round2.afterRequested", IsReloadRequested().ToString());

            Step = 3;
            s_SubPhase = 0;
            s_PhaseTicks = 0;
            LogEvent("round 3");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            EditorApplication.LockReloadAssemblies();
            EditorApplication.LockReloadAssemblies();
            EditorUtility.RequestScriptReload();
            PutFact("round3.lockedRequested", IsReloadRequested().ToString());
            PutFact("round3.lockedCanReload", CanReload().ToString());
            return;
        }

        // Step 3: sub-phases while locked (2 locks -> 1 lock -> 0 locks -> reload).
        if (step == 3)
        {
            if (HasReloadFinishedInRound(3))
            {
                if (++s_Wait < Settle) return;
                s_Wait = 0;
                PutFact("round3.afterRequested", IsReloadRequested().ToString());

                // Start Round 4: StartAssetEditing blocks & clears RequestScriptReload.
                Step = 4;
                s_SubPhase = 0;
                s_PhaseTicks = 0;
                s_CapturedLogs.Clear();
                s_CapturingLogs = true;
                LogEvent("round 4");
                s_PhaseStart = EditorApplication.timeSinceStartup;
                AssetDatabase.StartAssetEditing();
                EditorUtility.RequestScriptReload();
                PutFact("round4.immediateRequested", IsReloadRequested().ToString());
                return;
            }
            if (s_SubPhase == 0)
            {
                s_PhaseTicks++;
                if (s_PhaseTicks < 15 && EditorApplication.timeSinceStartup - s_PhaseStart < ShortWaitSeconds) return;
                PutFact("round3.stillLocked2.reloaded", HasReloadFinishedInRound(3).ToString());
                PutFact("round3.stillLocked2.requested", IsReloadRequested().ToString());

                EditorApplication.UnlockReloadAssemblies();
                PutFact("round3.afterUnlock1.canReload", CanReload().ToString());
                s_SubPhase = 1;
                s_PhaseTicks = 0;
                s_PhaseStart = EditorApplication.timeSinceStartup;
                return;
            }
            if (s_SubPhase == 1)
            {
                s_PhaseTicks++;
                if (s_PhaseTicks < 15 && EditorApplication.timeSinceStartup - s_PhaseStart < ShortWaitSeconds) return;
                PutFact("round3.stillLocked1.reloaded", HasReloadFinishedInRound(3).ToString());
                PutFact("round3.stillLocked1.requested", IsReloadRequested().ToString());

                int before = s_BeforeCount;
                EditorApplication.UnlockReloadAssemblies();
                PutFact("round3.afterUnlock2.canReload", CanReload().ToString());
                PutFact("round3.afterUnlock2.syncBeforeCount", (s_BeforeCount - before).ToString());
                PutFact("round3.afterUnlock2.requested", IsReloadRequested().ToString());
                s_SubPhase = 2;
                s_PhaseStart = EditorApplication.timeSinceStartup;
                return;
            }
            if (EditorApplication.timeSinceStartup - s_PhaseStart >= WaitSeconds)
            {
                PutFact("round3.afterRequested", IsReloadRequested().ToString());
                Step = 4;
                s_SubPhase = 0;
                s_PhaseTicks = 0;
                s_CapturedLogs.Clear();
                s_CapturingLogs = true;
                LogEvent("round 4");
                s_PhaseStart = EditorApplication.timeSinceStartup;
                AssetDatabase.StartAssetEditing();
                EditorUtility.RequestScriptReload();
                PutFact("round4.immediateRequested", IsReloadRequested().ToString());
            }
            return;
        }

        // Step 4: StartAssetEditing round.
        if (step == 4)
        {
            if (s_SubPhase == 0)
            {
                s_PhaseTicks++;
                bool cleared = !IsReloadRequested();
                if (!cleared && (s_PhaseTicks < 40 || EditorApplication.timeSinceStartup - s_PhaseStart < ShortWaitSeconds)) return;
                s_CapturingLogs = false;
                PutFact("round4.duringEditing.requested", IsReloadRequested().ToString());
                PutFact("round4.duringEditing.reloaded", HasReloadFinishedInRound(4).ToString());
                PutFact("round4.duringEditing.logs", string.Join(" || ", s_CapturedLogs));
                AssetDatabase.StopAssetEditing();
                s_SubPhase = 1;
                s_PhaseTicks = 0;
                s_PhaseStart = EditorApplication.timeSinceStartup;
                return;
            }
            s_PhaseTicks++;
            if (s_PhaseTicks < 20 && EditorApplication.timeSinceStartup - s_PhaseStart < ShortWaitSeconds) return;
            PutFact("round4.afterStop.reloaded", HasReloadFinishedInRound(4).ToString());
            PutFact("round4.afterStop.requested", IsReloadRequested().ToString());

            // Start Round 5: RequestScriptReload + RequestScriptCompilation together.
            Step = 5;
            LogEvent("round 5");
            s_PhaseStart = EditorApplication.timeSinceStartup;
            EditorUtility.RequestScriptReload();
            CompilationPipeline.RequestScriptCompilation();
            PutFact("round5.immediateRequested", IsReloadRequested().ToString());
            return;
        }

        // Step 5: wait for Round 5 reload, then Finish.
        if (step == 5)
        {
            if (!HasReloadFinishedInRound(5) && EditorApplication.timeSinceStartup - s_PhaseStart < WaitSeconds) return;
            if (++s_Wait < Settle) return;
            s_Wait = 0;
            PutFact("round5.afterRequested", IsReloadRequested().ToString());
            Step = 99;
            Finish();
        }
    }

    static bool IsPlayModeEvent(string line) => line.StartsWith("playMode:", StringComparison.Ordinal);

    static bool IsCompilationEvent(string line) =>
        line == "compilationStarted" || line == "compilationFinished" ||
        line == "assemblyCompilationStarted" || line == "assemblyCompilationFinished" ||
        line == "notRequired";

    static void Finish()
    {
        var lines = File.ReadAllLines(EventLog);
        var rows = new StringBuilder();
        void Put(string key, string value) =>
            rows.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(value.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");

        if (File.Exists(FactsFile))
        {
            foreach (var line in File.ReadAllLines(FactsFile))
            {
                int tab = line.IndexOf('\t');
                if (tab > 0) Put(line.Substring(0, tab), line.Substring(tab + 1));
            }
        }

        for (int round = 1; round <= 5; round++)
        {
            int begin = Array.IndexOf(lines, "round " + round);
            int end = Array.IndexOf(lines, "round " + (round + 1));
            if (end < 0) end = lines.Length;
            var events = begin < 0 ? Array.Empty<string>() : lines.Skip(begin + 1).Take(end - begin - 1).ToArray();
            string k = "round" + round + ".";
            Put(k + "playMode", string.Join(",", events.Where(IsPlayModeEvent)));
            var order = new List<string>();
            int compCount = 0;
            int beforeCount = 0;
            foreach (var e in events.Where(e => !IsPlayModeEvent(e)))
            {
                if (IsCompilationEvent(e)) compCount++;
                if (e == "beforeAssemblyReload") beforeCount++;
                string token = (e == "assemblyCompilationStarted" || e == "assemblyCompilationFinished" || e == "notRequired") ? "assembly" : e;
                if (order.Count == 0 || order[order.Count - 1] != token) order.Add(token);
            }
            Put(k + "order", string.Join(",", order));
            Put(k + "compilationEvents", (compCount > 0).ToString());
            Put(k + "reloadCount", beforeCount.ToString());
        }

        rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(Out, "values.jsonl"), rows.ToString());
        EditorApplication.Exit(0);
    }
}
