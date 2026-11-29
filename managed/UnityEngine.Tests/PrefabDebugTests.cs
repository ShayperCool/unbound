using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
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
        public void DebugCompilerWarningAndPlayerBuildErrorBypassUnityLoggerAndLogWithoutStackTrace()
        {
            var received = new List<(LogType Type, string Condition, string Stack)>();
            Application.LogCallback onLog = (c, s, t) => received.Add((t, c, s));
            bool prevEnabled = Debug.unityLogger.logEnabled;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Application.logMessageReceived += onLog;
            try
            {
                Debug.LogWarning("warn {0} raw", "Assets/A.cs", 10, 2);
                Debug.LogPlayerBuildError("err {0} raw", "Assets/B.cs", 20, 4);

                Assert.Equal(2, received.Count);
                Assert.Equal((LogType.Warning, "warn {0} raw", ""), received[0]);
                Assert.Equal((LogType.Error, "err {0} raw", ""), received[1]);

                // Disabling unityLogger or installing a custom ILogHandler does not suppress or divert
                // LogWarning(4) / LogPlayerBuildError(4) (matches prefabdebug dbg.*.loggerDisabled/customHandler).
                Debug.unityLogger.logEnabled = false;
                received.Clear();
                Debug.LogWarning("disabled warn", "Assets/A.cs", 1, 1);
                Debug.LogPlayerBuildError("disabled err", "Assets/A.cs", 1, 1);
                Assert.Equal(2, received.Count);
                Assert.Equal((LogType.Warning, "disabled warn", ""), received[0]);
                Assert.Equal((LogType.Error, "disabled err", ""), received[1]);

                Debug.unityLogger.logEnabled = true;
                Debug.unityLogger.logHandler = capture;
                received.Clear();
                Debug.LogWarning("custom warn", "Assets/B.cs", 2, 2);
                Debug.LogPlayerBuildError("custom err", "Assets/B.cs", 2, 2);
                Assert.Equal(2, received.Count);
                Assert.Empty(capture.Entries);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Debug.unityLogger.logEnabled = prevEnabled;
                Application.logMessageReceived -= onLog;
            }
        }

        [Fact]
        public void UndoSetSiblingIndexAndTransformSetSiblingIndexMatchContract()
        {
            Undo.ClearAll();
            var parent = new GameObject("Parent");
            var a = new GameObject("A");
            var b = new GameObject("B");
            var c = new GameObject("C");
            a.transform.SetParent(parent.transform);
            b.transform.SetParent(parent.transform);
            c.transform.SetParent(parent.transform);
            var r1 = new GameObject("Root1");
            var r2 = new GameObject("Root2");
            var ocKinds = new List<ObjectChangeKind>();
            ObjectChangeEvents.ObjectChangeEventsHandler onOc = (ref ObjectChangeEventStream stream) =>
            {
                for (int i = 0; i < stream.length; i++)
                    ocKinds.Add(stream.GetEventType(i));
            };
            ObjectChangeEvents.changesPublished += onOc;
            try
            {
                Assert.Throws<ArgumentNullException>(() => Undo.SetSiblingIndex(null, 0, "Null"));

                // Direct Transform.SetSiblingIndex(-5): child moves to end; scene root clamps to 0.
                a.transform.SetSiblingIndex(-5);
                Assert.Equal(2, a.transform.GetSiblingIndex());
                a.transform.SetSiblingIndex(0);

                r2.transform.SetSiblingIndex(-5);
                Assert.Equal(0, r2.transform.GetSiblingIndex());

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

                // Flush pending ObjectChangeEvents from earlier moves before testing each kind individually.
                ObjectChangeEvents.Publish();
                ocKinds.Clear();
                Undo.IncrementCurrentGroup();
                Undo.SetSiblingIndex(r1.transform, 0, "Move Root");
                ObjectChangeEvents.Publish();
                Assert.Equal(new[] { ObjectChangeKind.ChangeRootOrder }, ocKinds);

                // No-op Undo.SetSiblingIndex still records undo entry, dirties scene, and emits ChangeChildrenOrder.
                var sceneData = parent.scene.Data;
                if (sceneData != null) sceneData.IsDirty = false;
                ocKinds.Clear();
                Undo.IncrementCurrentGroup();
                Undo.SetSiblingIndex(c.transform, c.transform.GetSiblingIndex(), "NoOpMove");
                ObjectChangeEvents.Publish();
                if (sceneData != null) Assert.True(sceneData.IsDirty);
                Assert.Equal("NoOpMove", Undo.GetCurrentGroupName());
                Assert.Equal(new[] { ObjectChangeKind.ChangeChildrenOrder }, ocKinds);

                ocKinds.Clear();
                Undo.PerformUndo(); // NoOpMove
                ObjectChangeEvents.Publish();
                Assert.Equal(new[] { ObjectChangeKind.ChangeChildrenOrder }, ocKinds);

                ocKinds.Clear();
                Undo.PerformUndo(); // Move Root
                ObjectChangeEvents.Publish();
                Assert.Equal(new[] { ObjectChangeKind.ChangeRootOrder }, ocKinds);

                ocKinds.Clear();
                Undo.PerformUndo(); // Clamp Neg
                ObjectChangeEvents.Publish();
                Assert.Equal(new[] { ObjectChangeKind.ChangeChildrenOrder }, ocKinds);
                Assert.Equal(1, b.transform.GetSiblingIndex());
                Undo.PerformUndo(); // Clamp Hi
                Assert.Equal(1, a.transform.GetSiblingIndex());
                Undo.PerformUndo(); // Move C
                Assert.Equal(2, c.transform.GetSiblingIndex());

                ObjectChangeEvents.Publish();
                ocKinds.Clear();
                Undo.PerformRedo(); // Move C
                ObjectChangeEvents.Publish();
                Assert.Equal(new[] { ObjectChangeKind.ChangeChildrenOrder }, ocKinds);
                Assert.Equal(0, c.transform.GetSiblingIndex());
            }
            finally
            {
                ObjectChangeEvents.changesPublished -= onOc;
                ObjectChangeEvents.ClearPendingForDomainReload();
                Undo.ClearAll();
                Object.DestroyImmediate(parent);
                Object.DestroyImmediate(r1);
                Object.DestroyImmediate(r2);
            }
        }

        [Fact]
        public void PrefabUtilityValidationPlainCallbacksAndIconMatchContract()
        {
            var plain = new GameObject("Plain");
            var events = new List<string>();
            Action<GameObject, PrefabUnpackMode> onUnpacking = (g, m) => events.Add($"unpacking:{g.name}:{m}");
            Action<GameObject, PrefabUnpackMode> onUnpacked = (g, m) => events.Add($"unpacked:{g.name}:{m}");
            PrefabUtility.prefabInstanceUnpacking += onUnpacking;
            PrefabUtility.prefabInstanceUnpacked += onUnpacked;
            try
            {
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.GetIconForGameObject(null));
                // Plain object returns GameObjectStyles.gameObjectIcon (works on both measured and unmeasured releases without throwing).
                var icon = PrefabUtility.GetIconForGameObject(plain);
                Assert.Same(PrefabUtility.GameObjectStyles.gameObjectIcon, icon);

                Assert.False(PrefabUtility.HasPrefabInstanceAnyOverrides(null, false));
                Assert.False(PrefabUtility.HasPrefabInstanceAnyOverrides(plain, true));
                Assert.False(PrefabUtility.CheckIfAddingPrefabWouldResultInCyclicNesting(null, null));
                Assert.False(PrefabUtility.CheckIfAddingPrefabWouldResultInCyclicNesting(plain, plain));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.UnpackPrefabInstance(null, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction));
                Assert.Throws<ArgumentException>(() => PrefabUtility.UnpackPrefabInstance(plain, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(null, PrefabUnpackMode.Completely));

                // Direct UnpackPrefabInstanceAndReturnNewOutermostRoots on a plain GameObject returns empty and fires callbacks (pf.unpack.plainDirect).
                events.Clear();
                var empty = PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(plain, PrefabUnpackMode.OutermostRoot);
                Assert.Empty(empty);
                Assert.Equal(new[] { "unpacking:Plain:OutermostRoot", "unpacked:Plain:OutermostRoot" }, events);
            }
            finally
            {
                PrefabUtility.prefabInstanceUnpacking -= onUnpacking;
                PrefabUtility.prefabInstanceUnpacked -= onUnpacked;
                Object.DestroyImmediate(plain);
            }
        }
    }
}
