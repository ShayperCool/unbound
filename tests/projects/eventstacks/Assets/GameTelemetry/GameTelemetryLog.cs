using System.Runtime.CompilerServices;
using UnityEngine;

public static class GameTelemetryLog
{
    [MethodImpl(MethodImplOptions.NoInlining)]
    public static void LogTelemetry(string message) => WriteTelemetry(message);

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void WriteTelemetry(string message) => Debug.LogFormat(LogType.Log, LogOption.None, null, "{0}", message);
}
