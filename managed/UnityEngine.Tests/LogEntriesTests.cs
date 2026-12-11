using System;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Serial")]
    public class LogEntriesTests
    {
        [Fact]
        public void RecordsLogsSupportsFilteringCollapseClearAndStickyRemoval()
        {
            LogEntries.ResetForTests();
            try
            {
                Assert.Equal(0, LogEntries.GetCount());
                Assert.Equal("", LogEntries.GetStatusText());
                Assert.Equal(0, LogEntries.GetStatusMask());
                Assert.Equal(-1, LogEntries.GetStatusViewErrorIndex());

                // Emit identical duplicate logs from the same callsite for collapse control (even when stack traces are enabled).
                for (int i = 0; i < 2; i++) Debug.Log("alpha-msg");
                Debug.LogWarning("beta-warn");
                Debug.LogError("gamma-err");
                // Unbound internal diagnostics must stay out of UnityEditor.LogEntries.
                Debug.Log("Unbound: internal diagnostic control");

                Assert.Equal(4, LogEntries.StartGettingEntries());
                var snapshotEntry = new LogEntry();
                Assert.True(LogEntries.GetEntryInternal(0, snapshotEntry));
                int snapshotGlobal0 = snapshotEntry.globalLineIndex;
                // Logging inside a StartGettingEntries/EndGettingEntries bracket must not disturb the snapshot.
                Debug.Log("during-snapshot");
                Assert.Equal(4, LogEntries.GetCount());
                Assert.Equal(0, LogEntries.GetEntryRowIndex(snapshotGlobal0, 0));
                Assert.Equal(-1, LogEntries.GetEntryRowIndex(snapshotGlobal0 + 4, 0));
                LogEntries.EndGettingEntries();
                Assert.Equal(5, LogEntries.GetCount());
                LogEntries.Clear();

                for (int i = 0; i < 2; i++) Debug.Log("alpha-msg");
                Debug.LogWarning("beta-warn");
                Debug.LogError("gamma-err");
                Assert.Equal(4, LogEntries.GetCount());

                int errCount = -1, warnCount = -1, logCount = -1;
                LogEntries.GetCountsByType(ref errCount, ref warnCount, ref logCount);
                Assert.Equal(1, errCount);
                Assert.Equal(1, warnCount);
                Assert.Equal(2, logCount);

                var entry = new LogEntry();
                Assert.True(LogEntries.GetEntryInternal(0, entry));
                Assert.StartsWith("alpha-msg", entry.message);
                Assert.Equal((int)LogMessageFlags.DebugLog, entry.mode);
                Assert.Equal(1, LogEntries.GetEntryCount(0));

                // Out-of-range and null controls.
                Assert.False(LogEntries.GetEntryInternal(-1, entry));
                Assert.False(LogEntries.GetEntryInternal(99, entry));
                Assert.False(LogEntries.GetEntryInternal(0, null));
                Assert.Equal(0, LogEntries.GetEntryCount(99));

                // GetEntryRowIndex with exact hint and stale hint.
                int globalIdx = entry.globalLineIndex;
                Assert.Equal(0, LogEntries.GetEntryRowIndex(globalIdx, 0));
                Assert.Equal(0, LogEntries.GetEntryRowIndex(globalIdx, 3));
                Assert.Equal(-1, LogEntries.GetEntryRowIndex(999999, 0));

                // GetLinesAndModeFromEntryInternal truncates to requested line count.
                int mask = 0;
                string preview = null;
                LogEntries.GetLinesAndModeFromEntryInternal(3, 1, ref mask, ref preview);
                Assert.Equal((int)LogMessageFlags.DebugError, mask);
                Assert.Equal("gamma-err", preview);

                // Status bar reflects latest entry.
                Assert.Equal("gamma-err", LogEntries.GetStatusText());
                Assert.Equal((int)LogMessageFlags.DebugError, LogEntries.GetStatusMask());
                Assert.Equal(3, LogEntries.GetStatusViewErrorIndex());

                // Collapse mode merges identical entries, tracks count, and maps GetStatusViewErrorIndex to the collapsed row.
                LogEntries.Clear();
                for (int i = 0; i < 2; i++)
                {
                    if (i == 1) Debug.LogWarning("middle-warn");
                    Debug.Log("dup-status");
                }
                LogEntries.SetConsoleFlag(1, true); // Collapse
                Assert.Equal(2, LogEntries.GetCount());
                Assert.Equal(2, LogEntries.GetEntryCount(0));
                Assert.Equal(0, LogEntries.GetStatusViewErrorIndex());
                // When latest entry's log level is hidden, status row index is -1.
                LogEntries.SetConsoleFlag(128, false); // LogLevelLog off
                Assert.Equal(-1, LogEntries.GetStatusViewErrorIndex());
                LogEntries.SetConsoleFlag(128, true);
                LogEntries.SetConsoleFlag(1, false);
                LogEntries.Clear();

                for (int i = 0; i < 2; i++) Debug.Log("alpha-msg");
                Debug.LogWarning("beta-warn");
                Debug.LogError("gamma-err");
                LogEntries.SetConsoleFlag(1, true); // Collapse
                Assert.Equal(3, LogEntries.GetCount());
                Assert.Equal(2, LogEntries.GetEntryCount(0));
                LogEntries.GetCountsByType(ref errCount, ref warnCount, ref logCount);
                Assert.Equal(1, errCount);
                Assert.Equal(1, warnCount);
                Assert.Equal(1, logCount);
                LogEntries.SetConsoleFlag(1, false);
                Assert.Equal(4, LogEntries.GetCount());

                // Log-level toggle hides warnings from visible rows while preserving GetCountsByType.
                LogEntries.SetConsoleFlag(256, false); // LogLevelWarning
                Assert.Equal(3, LogEntries.GetCount());
                LogEntries.GetCountsByType(ref errCount, ref warnCount, ref logCount);
                Assert.Equal(1, warnCount);
                LogEntries.SetConsoleFlag(256, true);
                Assert.Equal(4, LogEntries.GetCount());

                // Filtering text (case-insensitive).
                LogEntries.SetFilteringText("GAMMA");
                Assert.Equal("GAMMA", LogEntries.GetFilteringText());
                Assert.Equal(1, LogEntries.GetCount());
                Assert.True(LogEntries.GetEntryInternal(0, entry));
                Assert.StartsWith("gamma-err", entry.message);
                LogEntries.SetFilteringText("");
                Assert.Equal(4, LogEntries.GetCount());

                // Sticky entry survives Clear() and is removed by LogEntry.RemoveLogEntriesByMode.
                var sticky = new LogEntry
                {
                    message = "sticky compile error",
                    file = "Assets/Test.cs",
                    line = 12,
                    column = 4,
                    mode = (int)(LogMessageFlags.kScriptCompileError | LogMessageFlags.kStickyLog),
                };
                LogEntries.AddMessageWithDoubleClickCallback(sticky);
                Assert.Equal(5, LogEntries.GetCount());

                LogEntries.Clear();
                Assert.Equal(1, LogEntries.GetCount());
                Assert.True(LogEntries.GetEntryInternal(0, entry));
                Assert.Equal("sticky compile error", entry.message);
                Assert.Equal("Assets/Test.cs", entry.file);
                Assert.Equal(12, entry.line);
                Assert.Equal(4, entry.column);

                LogEntry.RemoveLogEntriesByMode((int)LogMessageFlags.kStickyLog);
                Assert.Equal(0, LogEntries.GetCount());
            }
            finally
            {
                LogEntries.ResetForTests();
            }
        }

        [Fact]
        public void RecordsUtf8AndUtf16CallstackOffsetsAndWorksViaReflection()
        {
            LogEntries.ResetForTests();
            try
            {
                const string nonAsciiMessage = "αβγ-message";
                LogEntries.Record(LogType.Error, nonAsciiMessage, "StackFrame:Method ()", null);

                // Reflection access pattern used by Editor tooling against internal UnityEditor types.
                var logEntriesType = typeof(LogEntries);
                var logEntryType = typeof(LogEntry);
                var entryObj = Activator.CreateInstance(logEntryType);
                Assert.NotNull(entryObj);

                int count = (int)logEntriesType.GetMethod("GetCount", BindingFlags.Static | BindingFlags.Public).Invoke(null, null);
                Assert.Equal(1, count);

                var getEntry = logEntriesType.GetMethod("GetEntryInternal", BindingFlags.Static | BindingFlags.Public);
                Assert.True((bool)getEntry.Invoke(null, new[] { (object)0, entryObj }));

                var entry = (LogEntry)entryObj;
                Assert.Equal(nonAsciiMessage + "\nStackFrame:Method ()", entry.message);
                Assert.Equal(nonAsciiMessage.Length + 1, entry.callstackTextStartUTF16);
                Assert.Equal(Encoding.UTF8.GetByteCount(nonAsciiMessage) + 1, entry.callstackTextStartUTF8);
                Assert.Equal("StackFrame:Method ()", entry.message.Substring(entry.callstackTextStartUTF16));

                // Non-UI callbacks execute cleanly without throwing.
                LogEntries.RowGotDoubleClicked(0);
                LogEntries.OpenFileOnSpecificLineAndColumn("Assets/Test.cs", 1, 1);
                LogEntries.ClickStatusBar(1);
                Assert.Contains("RecordsUtf8AndUtf16CallstackOffsetsAndWorksViaReflection",
                    LogEntries.GetCallstackFormattedSignatureInternal(MethodBase.GetCurrentMethod()));

                // CRLF first-line extraction trims trailing '\r'.
                LogEntries.Record(LogType.Log, "line1\r\nline2", "", null);
                Assert.Equal("line1", LogEntries.GetStatusText());

                // Worker-thread Debug.Log with a UnityEngine.Object context must not trigger MainThreadCheck.
                var contextObj = new GameObject("WorkerLogContext");
                int expectedInstanceId = contextObj.GetInstanceID();
                Exception workerException = null;
                var worker = new System.Threading.Thread(() =>
                {
                    try { Debug.Log("from-worker", contextObj); }
                    catch (Exception ex) { workerException = ex; }
                });
                worker.Start();
                worker.Join();
                UnityEngine.Object.DestroyImmediate(contextObj);
                Assert.Null(workerException);
                var workerEntry = new LogEntry();
                Assert.True(LogEntries.GetEntryInternal(LogEntries.GetCount() - 1, workerEntry));
                Assert.StartsWith("from-worker", workerEntry.message);
                Assert.Equal(expectedInstanceId, workerEntry.instanceID);
            }
            finally
            {
                LogEntries.ResetForTests();
            }
        }
    }
}
