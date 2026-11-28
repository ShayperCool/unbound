using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

public sealed class LogPolicyProbe : MonoBehaviour
{
    const string Env = "LOG_POLICY_PROBE_OUT";
    const string Marker = "log-policy-control";
    static string s_Stack;
    static LogType s_Type;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Env)))
            new GameObject(nameof(LogPolicyProbe)).AddComponent<LogPolicyProbe>();
    }

    static void Receive(string message, string stack, LogType type)
    {
        if (message != Marker) return;
        s_Stack = stack;
        s_Type = type;
    }

    static string Json(string value) => "\"" + value.Replace("\\", "\\\\").Replace("\"", "\\\"")
        .Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t") + "\"";

    void Start()
    {
        string output = Environment.GetEnvironmentVariable(Env);
        Directory.CreateDirectory(output);
        Application.logMessageReceived += Receive;
        var severities = new[] { LogType.Log, LogType.Warning, LogType.Error };
        foreach (var type in severities)
            Application.SetStackTraceLogType(type, StackTraceLogType.ScriptOnly);

        using (var file = new StreamWriter(Path.Combine(output, "values.jsonl"), false, new UTF8Encoding(false)))
        {
            Capture(file, "scriptOnly.default.log", () => Debug.Log(Marker));
            Capture(file, "scriptOnly.default.warning", () => Debug.LogWarning(Marker));
            Capture(file, "scriptOnly.default.error", () => Debug.LogError(Marker));
            Capture(file, "scriptOnly.format.log", () => Debug.LogFormat("{0}", Marker));
            Capture(file, "scriptOnly.format.context", () => Debug.LogFormat(this, "{0}", Marker));
            Capture(file, "scriptOnly.format.option", () => Debug.LogFormat(LogType.Warning, LogOption.None, this, "{0}", Marker));
            Capture(file, "scriptOnly.log.none", () => Debug.LogFormat(LogType.Log, LogOption.NoStacktrace, null, Marker));
            Capture(file, "scriptOnly.warn.none", () => Debug.LogFormat(LogType.Warning, LogOption.NoStacktrace, null, Marker));
            Capture(file, "scriptOnly.error.none", () => Debug.LogFormat(LogType.Error, LogOption.NoStacktrace, null, Marker));
            Capture(file, "scriptOnly.context.warning", () => Debug.LogWarning(Marker, this));
            Capture(file, "scriptOnly.logger.log", () => Debug.unityLogger.Log(Marker));
            Capture(file, "scriptOnly.logger.handler", () => Debug.unityLogger.logHandler.LogFormat(LogType.Log, null, Marker));
            foreach (var type in severities)
                Application.SetStackTraceLogType(type, StackTraceLogType.None);
            Capture(file, "none.default.log", () => Debug.Log(Marker));
            Capture(file, "none.default.warning", () => Debug.LogWarning(Marker));
            Capture(file, "none.default.error", () => Debug.LogError(Marker));
            file.WriteLine("{\"k\":\"complete\",\"v\":true}");
        }
        Application.logMessageReceived -= Receive;
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static void Capture(StreamWriter file, string name, Action send)
    {
        s_Stack = null;
        send();
        if (s_Stack == null) throw new InvalidOperationException($"No log event for {name}.");
        file.WriteLine("{\"k\":" + Json(name) + ",\"v\":" + Json(s_Type + "\n" + s_Stack) + "}");
    }
}
