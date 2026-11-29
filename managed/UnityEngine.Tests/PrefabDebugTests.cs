using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class PrefabDebugTests
    {
        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void DebugCompilerWarningAndPlayerBuildErrorLogWithoutStackTrace()
        {
            var received = new List<(LogType Type, string Condition, string Stack)>();
            Application.LogCallback onLog = (c, s, t) => received.Add((t, c, s));
            Application.logMessageReceived += onLog;
            try
            {
                Debug.LogWarning("warn {0} raw", "Assets/A.cs", 10, 2);
                Debug.LogPlayerBuildError("err {0} raw", "Assets/B.cs", 20, 4);

                Assert.Equal(2, received.Count);
                Assert.Equal((LogType.Warning, "warn {0} raw", ""), received[0]);
                Assert.Equal((LogType.Error, "err {0} raw", ""), received[1]);
            }
            finally
            {
                Application.logMessageReceived -= onLog;
            }

            // Custom log handler receives the message via unityLogger.
            var prev = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                Debug.LogWarning("custom warn", "Assets/A.cs", 1, 1);
                Debug.LogPlayerBuildError("custom err", "Assets/B.cs", 2, 2);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message == "custom warn");
                Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "custom err");
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }
        }

        [Fact]
        public void UndoSetSiblingIndexReordersClampsAndSupportsUndoRedo()
        {
            Undo.ClearAll();
            var parent = new GameObject("Parent");
            var a = new GameObject("A");
            var b = new GameObject("B");
            var c = new GameObject("C");
            a.transform.SetParent(parent.transform);
            b.transform.SetParent(parent.transform);
            c.transform.SetParent(parent.transform);
            try
            {
                Assert.Throws<ArgumentNullException>(() => Undo.SetSiblingIndex(null, 0, "Null"));

                Undo.IncrementCurrentGroup();
                Undo.SetSiblingIndex(c.transform, 0, "Move C");
                Assert.Equal(0, c.transform.GetSiblingIndex());
                Assert.Equal("Move C", Undo.GetCurrentGroupName());

                Undo.IncrementCurrentGroup();
                Undo.SetSiblingIndex(a.transform, 99, "Clamp Hi");
                Assert.Equal(2, a.transform.GetSiblingIndex());

                Undo.IncrementCurrentGroup();
                Undo.SetSiblingIndex(b.transform, -5, "Clamp Neg");
                Assert.Equal(2, b.transform.GetSiblingIndex());

                var undoNames = new List<string>();
                var redoNames = new List<string>();
                Undo.GetRecords(undoNames, redoNames);
                Assert.Equal(new[] { "Move C", "Clamp Hi", "Clamp Neg" }, undoNames);
                Assert.Empty(redoNames);

                Undo.PerformUndo();
                Assert.Equal(1, b.transform.GetSiblingIndex());
                Undo.PerformUndo();
                Assert.Equal(1, a.transform.GetSiblingIndex());
                Undo.PerformUndo();
                Assert.Equal(2, c.transform.GetSiblingIndex());

                Undo.PerformRedo();
                Assert.Equal(0, c.transform.GetSiblingIndex());
            }
            finally
            {
                Undo.ClearAll();
                Object.DestroyImmediate(parent);
            }
        }

        [Fact]
        public void PrefabUtilityNullAndPlainObjectValidationMatchesContract()
        {
            var plain = new GameObject("Plain");
            try
            {
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.GetIconForGameObject(null));
                Assert.False(PrefabUtility.HasPrefabInstanceAnyOverrides(null, false));
                Assert.False(PrefabUtility.HasPrefabInstanceAnyOverrides(plain, true));
                Assert.False(PrefabUtility.CheckIfAddingPrefabWouldResultInCyclicNesting(null, null));
                Assert.False(PrefabUtility.CheckIfAddingPrefabWouldResultInCyclicNesting(plain, plain));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.UnpackPrefabInstance(null, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction));
                Assert.Throws<ArgumentException>(() => PrefabUtility.UnpackPrefabInstance(plain, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(null, PrefabUnpackMode.Completely));
                Assert.Throws<ArgumentException>(() => PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(plain, PrefabUnpackMode.Completely));
            }
            finally
            {
                Object.DestroyImmediate(plain);
            }
        }
    }
}
