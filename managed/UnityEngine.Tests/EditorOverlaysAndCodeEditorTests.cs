using System;
using System.Collections.Generic;
using Unity.CodeEditor;
using UnityEditor;
using UnityEditor.Overlays;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditorOverlaysAndCodeEditorTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        sealed class FakeCodeEditor : IExternalCodeEditor
        {
            public CodeEditor.Installation[] Installations => new[] { new CodeEditor.Installation { Name = "FakeIDE", Path = "/opt/fake-ide" } };
            public bool TryGetInstallationForPath(string editorPath, out CodeEditor.Installation installation)
            {
                if (editorPath == "/opt/fake-ide")
                {
                    installation = Installations[0];
                    return true;
                }
                installation = default;
                return false;
            }
            public void OnGUI() { }
            public void SyncIfNeeded(string[] addedFiles, string[] deletedFiles, string[] movedFiles, string[] movedFromFiles, string[] importedFiles) { }
            public void SyncAll() { }
            public void Initialize(string editorInstallationPath) { }
            public bool OpenProject(string filePath = "", int line = -1, int column = -1) => true;
        }

        [Fact]
        public void EditorWindowOverlayCanvasAndInspectorIsVisibleMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            var otherWindow = ScriptableObject.CreateInstance<EditorWindow>();
            var host = ScriptableObject.CreateInstance<HostView>();
            try
            {
                // Fresh EditorWindow owns an uninitialized OverlayCanvas with empty overlays and overlaysEnabled == false.
                Assert.NotNull(window.overlayCanvas);
                Assert.Empty(window.overlayCanvas.overlays);
                Assert.False(window.overlayCanvas.overlaysEnabled);
                Assert.NotNull(inspector.overlayCanvas);
                Assert.NotSame(window.overlayCanvas, inspector.overlayCanvas);

                // Serialization and cloning invoke OnBeforeSerialize/OnAfterDeserialize cleanly without throwing.
                var json = EditorJsonUtility.ToJson(window);
                Assert.Contains("m_OverlayCanvas", json, StringComparison.Ordinal);
                var clone = Object.Instantiate(window);
                try
                {
                    Assert.NotNull(clone.overlayCanvas);
                    Assert.NotSame(window.overlayCanvas, clone.overlayCanvas);
                    Assert.Empty(clone.overlayCanvas.overlays);
                    Assert.False(clone.overlayCanvas.overlaysEnabled);
                }
                finally
                {
                    Object.DestroyImmediate(clone);
                }

                // InspectorWindow.isVisible dereferences m_Parent.actualView == this (NullReferenceException when detached).
                Assert.Throws<NullReferenceException>(() => _ = inspector.isVisible);

                inspector.m_Parent = host;
                host.SetActualViewForLayout(otherWindow);
                Assert.False(inspector.isVisible);
                host.SetActualViewForLayout(inspector);
                Assert.True(inspector.isVisible);
            }
            finally
            {
                inspector.m_Parent = null;
                host.SetActualViewForLayout(null);
                Object.DestroyImmediate(host);
                Object.DestroyImmediate(otherWindow);
                Object.DestroyImmediate(inspector);
                Object.DestroyImmediate(window);
            }
        }

        [Fact]
        public void CodeEditorDefaultsToDefaultExternalCodeEditorAndHonorsRegisteredEditors()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.OnGUI");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.OpenProject");

            var fake = new FakeCodeEditor();
            var ce = new CodeEditor();
            try
            {
                // Default editor is DefaultExternalCodeEditor with null Installations.
                var current = ce.CurrentCodeEditor;
                Assert.NotNull(current);
                Assert.IsType<DefaultExternalCodeEditor>(current);
                Assert.Null(current.Installations);
                Assert.Equal("", ce.CurrentInstallation.Name);
                Assert.Equal("", ce.CurrentInstallation.Path);

                // Null paths throw ArgumentException matching Unity 6000.0 CodeEditor.cs.
                Assert.Throws<ArgumentException>(() => ce.GetCodeEditorForPath(null));
                Assert.Throws<ArgumentException>(() => ce.GetInstallationForPath(null));
                Assert.Throws<ArgumentException>(() => ce.SetCodeEditor(null));

                // Unregistered custom path falls back to DefaultExternalCodeEditor with friendly "(internal)" name.
                Assert.Same(current, ce.GetCodeEditorForPath("/usr/bin/my-editor"));
                var customInstall = ce.GetInstallationForPath("/usr/bin/my-editor");
                Assert.Equal("my-editor (internal)", customInstall.Name);
                Assert.Equal("/usr/bin/my-editor", customInstall.Path);

                // Registered editor takes precedence over fallback.
                CodeEditor.Register(fake);
                Assert.Same(fake, ce.GetCodeEditorForPath("/opt/fake-ide"));
                ce.SetCodeEditor("/opt/fake-ide");
                Assert.Same(fake, ce.CurrentCodeEditor);
                Assert.Equal("FakeIDE", ce.CurrentInstallation.Name);

                // DefaultExternalCodeEditor no-ops and loud notices.
                current.SyncAll();
                current.SyncIfNeeded(Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>());
                current.Initialize("/usr/bin/my-editor");
                current.OnGUI();
                Assert.False(current.OpenProject("Assets/Test.cs", 1, 1));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.OnGUI", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.OpenProject", StringComparison.Ordinal));
            }
            finally
            {
                CodeEditor.Unregister(fake);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesFallbackBehaviorAndEmitsStubNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.overlayCanvas");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.OverlayCanvas.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.OverlayCanvas.overlays");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.OverlayCanvas.overlaysEnabled");
            Unbound.Runtime.Stubs.Forget("UnityEditor.InspectorWindow.isVisible");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HostView.actualView");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.Installations");

            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            var host = ScriptableObject.CreateInstance<HostView>();
            try
            {
                Assert.Null(window.overlayCanvas);
                Assert.False(inspector.isVisible);
                Assert.Null(host.actualView);

                var canvas = new OverlayCanvas();
                Assert.Empty(canvas.overlays);
                Assert.False(canvas.overlaysEnabled);

                var ce = new CodeEditor();
                Assert.Null(ce.CurrentCodeEditor);
                var def = new DefaultExternalCodeEditor();
                Assert.Empty(def.Installations);

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.overlayCanvas", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.InspectorWindow.isVisible", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.HostView.actualView", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.overlays", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.overlaysEnabled", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.Installations", StringComparison.Ordinal));
            }
            finally
            {
                Object.DestroyImmediate(host);
                Object.DestroyImmediate(inspector);
                Object.DestroyImmediate(window);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
