using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;

public sealed class LogPolicyControls : MonoBehaviour
{
    const string Env = "LOG_POLICY_CONTROLS_OUT";
    const string Marker = "log-policy-controls";
    const string WorkerMarker = "log-policy-worker";
    const int WorkerLogs = 64;
    static string s_Stack;
    static int s_WorkerMessages;
    static int s_WorkerStacks;
    static int s_WorkerNoneEmpty;
    static int s_WorkerScriptPresent;
    static int s_WorkerMismatches;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Env)))
            new GameObject(nameof(LogPolicyControls)).AddComponent<LogPolicyControls>();
    }

    static void Receive(string message, string stack, LogType type)
    {
        if (message.EndsWith(Marker, StringComparison.Ordinal)) s_Stack = stack;
    }

    static void ReceiveThreaded(string message, string stack, LogType type)
    {
        const string Prefix = WorkerMarker + ":";
        if (type != LogType.Error || !message.StartsWith(Prefix, StringComparison.Ordinal)) return;
        Interlocked.Increment(ref s_WorkerMessages);
        bool hasStack = !string.IsNullOrEmpty(stack);
        if (hasStack) Interlocked.Increment(ref s_WorkerStacks);
        if (!int.TryParse(message.Substring(Prefix.Length), NumberStyles.Integer, CultureInfo.InvariantCulture, out int phase)
            || phase < 0 || phase >= WorkerLogs)
        {
            Interlocked.Increment(ref s_WorkerMismatches);
            return;
        }
        bool suppressed = (phase & 1) == 0;
        if (suppressed)
        {
            if (!hasStack) Interlocked.Increment(ref s_WorkerNoneEmpty);
            else Interlocked.Increment(ref s_WorkerMismatches);
        }
        else
        {
            if (hasStack && stack.Contains("LogPolicyControls")) Interlocked.Increment(ref s_WorkerScriptPresent);
            else Interlocked.Increment(ref s_WorkerMismatches);
        }
    }

    static void Row(TextWriter file, string name, bool value) =>
        file.WriteLine("{\"k\":\"" + name + "\",\"v\":" + (value ? "true" : "false") + "}");
    static void Count(TextWriter file, string name, int value) =>
        file.WriteLine("{\"k\":\"" + name + "\",\"v\":" + value.ToString(CultureInfo.InvariantCulture) + "}");

    void Start()
    {
        string directory = Environment.GetEnvironmentVariable(Env);
        Directory.CreateDirectory(directory);
        Application.logMessageReceived += Receive;

        using (var file = new StreamWriter(Path.Combine(directory, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.ScriptOnly);
            Application.SetStackTraceLogType(LogType.Warning, StackTraceLogType.None);
            Application.SetStackTraceLogType(LogType.Error, StackTraceLogType.ScriptOnly);
            Row(file, "mixed.log.stack", HasStack(() => Debug.Log(Marker)));
            Row(file, "mixed.warning.stack", HasStack(() => Debug.LogWarning(Marker)));
            Row(file, "mixed.error.stack", HasStack(() => Debug.LogError(Marker)));
            _ = HasStack(() => GameTelemetryLog.LogTelemetry(Marker));
            Row(file, "telemetry.inner", s_Stack.Contains("GameTelemetryLog:WriteTelemetry"));
            Row(file, "telemetry.outer", s_Stack.Contains("GameTelemetryLog:LogTelemetry"));

            var original = typeof(GameTelemetryLog).Assembly;
            var loaded = Assembly.Load(File.ReadAllBytes(original.Location));
            Row(file, "runtimeLoaded.independent", !ReferenceEquals(loaded, original));
            var write = loaded.GetType(nameof(GameTelemetryLog)).GetMethod(nameof(GameTelemetryLog.LogTelemetry));
            _ = HasStack(() => write.Invoke(null, new object[] { Marker }));
            Row(file, "runtimeLoaded.inner", s_Stack.Contains("GameTelemetryLog:WriteTelemetry"));
            Row(file, "runtimeLoaded.outer", s_Stack.Contains("GameTelemetryLog:LogTelemetry"));
            Row(file, "runtimeLoaded.reflectionInvoke", s_Stack.Contains("System.Reflection.RuntimeMethodInfo:Invoke"));
            Row(file, "runtimeLoaded.methodBaseInvoke", s_Stack.Contains("System.Reflection.MethodBase:Invoke"));
            Row(file, "runtimeLoaded.anyReflection", s_Stack.Contains("System.Reflection."));
            Row(file, "runtimeLoaded.caller", s_Stack.Contains("LogPolicyControls:HasStack") && s_Stack.Contains("LogPolicyControls:Start"));

            Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.Full);
            Row(file, "full.handler.stack", HasStack(HandlerOuter));
            Row(file, "full.tagged.stack", HasStack(TaggedOuter));

            ExerciseWorker(file);
            Row(file, "complete", true);
        }
        Application.logMessageReceived -= Receive;
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static bool HasStack(Action write)
    {
        s_Stack = null;
        write();
        if (s_Stack == null) throw new InvalidOperationException("No log callback for the control.");
        return s_Stack.Length != 0;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void HandlerOuter() => HandlerCaller();
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void HandlerCaller() => HandlerLeaf();
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void HandlerLeaf() => Debug.unityLogger.logHandler.LogFormat(LogType.Log, null, Marker);
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void TaggedOuter() => TaggedCaller();
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void TaggedCaller() => TaggedLeaf();
    [MethodImpl(MethodImplOptions.NoInlining)]
    static void TaggedLeaf() => Debug.unityLogger.Log(LogType.Log, "tag", Marker);

    static void ExerciseWorker(TextWriter file)
    {
        Application.logMessageReceivedThreaded += ReceiveThreaded;
        using var phase = new Barrier(2);
        var worker = new Thread(() =>
        {
            for (int i = 0; i < WorkerLogs; i++)
            {
                AwaitTurn(phase);
                Debug.LogError(WorkerMarker + ":" + i.ToString(CultureInfo.InvariantCulture));
                AwaitTurn(phase);
            }
        });
        worker.Start();
        for (int i = 0; i < WorkerLogs; i++)
        {
            bool suppressed = (i & 1) == 0;
            Application.SetStackTraceLogType(LogType.Error, suppressed ? StackTraceLogType.None : StackTraceLogType.ScriptOnly);
            AwaitTurn(phase);
            Application.SetStackTraceLogType(LogType.Assert, suppressed ? StackTraceLogType.ScriptOnly : StackTraceLogType.None);
            AwaitTurn(phase);
        }
        if (!worker.Join(TimeSpan.FromSeconds(10))) throw new TimeoutException("Worker log callbacks timed out.");
        Application.logMessageReceivedThreaded -= ReceiveThreaded;
        Count(file, "worker.error.callbacks", s_WorkerMessages);
        Count(file, "worker.error.stacks", s_WorkerStacks);
        Count(file, "worker.error.noneEmpty", s_WorkerNoneEmpty);
        Count(file, "worker.error.scriptPresent", s_WorkerScriptPresent);
        Count(file, "worker.error.mismatches", s_WorkerMismatches);
    }

    static void AwaitTurn(Barrier phase)
    {
        if (!phase.SignalAndWait(TimeSpan.FromSeconds(10))) throw new TimeoutException("A logging phase timed out.");
    }
}
