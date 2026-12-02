using System;
using System.Collections.Generic;
using Unity.CodeEditor;
using UnityEditor;
using UnityEditor.Overlays;
using UnityEngine;
using UnityEngine.UIElements;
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

        sealed class TestOverlay : Overlay
        {
            public override VisualElement CreatePanelContent() => new VisualElement();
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
        public void EditorWindowOverlayCanvasHostViewAndInspectorIsVisibleMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.Overlay.ctor");

            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            var otherWindow = ScriptableObject.CreateInstance<EditorWindow>();
            var host = ScriptableObject.CreateInstance<HostView>();
            try
            {
                // Overlay keeps abstract CreatePanelContent and loud [Stub] constructor.
                Assert.True(typeof(Overlay).GetMethod(nameof(Overlay.CreatePanelContent))!.IsAbstract);
                capture.Logs.Clear();
                _ = new TestOverlay();
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.Overlay.ctor", StringComparison.Ordinal));

                // Fresh EditorWindow owns an uninitialized OverlayCanvas with empty overlays and overlaysEnabled == false.
                Assert.NotNull(window.overlayCanvas);
                Assert.Empty(window.overlayCanvas.overlays);
                Assert.False(window.overlayCanvas.overlaysEnabled);
                Assert.NotNull(inspector.overlayCanvas);
                Assert.NotSame(window.overlayCanvas, inspector.overlayCanvas);

                // Serialization and cloning invoke OnBeforeSerialize/OnAfterDeserialize cleanly with zero warnings/exceptions.
                capture.Logs.Clear();
                var json = EditorJsonUtility.ToJson(window);
                Assert.Contains("m_OverlayCanvas", json, StringComparison.Ordinal);
                var clone = Object.Instantiate(window);
                try
                {
                    Assert.Empty(capture.Logs);
                    Assert.NotNull(clone.overlayCanvas);
                    Assert.NotSame(window.overlayCanvas, clone.overlayCanvas);
                    Assert.Empty(clone.overlayCanvas.overlays);
                    Assert.False(clone.overlayCanvas.overlaysEnabled);
                }
                finally
                {
                    Object.DestroyImmediate(clone);
                }

                // HostView.minSize/maxSize defer to base.minSize/maxSize when undocked (matching Unity 6000.0 HostView.cs).
                Assert.Equal(Vector2.zero, host.minSize);
                Assert.Equal(Vector2.zero, host.maxSize);
                host.SetMinMaxSizes(new Vector2(200f, 150f), new Vector2(800f, 600f));
                Assert.Equal(new Vector2(200f, 150f), host.minSize);
                Assert.Equal(new Vector2(800f, 600f), host.maxSize);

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
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void CodeEditorDefaultsToDefaultExternalCodeEditorAndHonorsRegisteredEditors()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.OSUtil.GetAppFriendlyName");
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

                // Unregistered custom path falls back to DefaultExternalCodeEditor and emits loud OSUtil.GetAppFriendlyName notice.
                Assert.Same(current, ce.GetCodeEditorForPath("/usr/bin/my-editor"));
                var customInstall = ce.GetInstallationForPath("/usr/bin/my-editor");
                Assert.Equal("/usr/bin/my-editor", customInstall.Name);
                Assert.Equal("/usr/bin/my-editor", customInstall.Path);
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.OSUtil.GetAppFriendlyName", StringComparison.Ordinal));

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
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.OverlayCanvas.OnBeforeSerialize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.Overlays.OverlayCanvas.OnAfterDeserialize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.InspectorWindow.isVisible");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HostView.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HostView.minSize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HostView.maxSize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.HostView.actualView");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.Installations");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.TryGetInstallationForPath");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.OnGUI");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.SyncIfNeeded");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.SyncAll");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.Initialize");
            Unbound.Runtime.Stubs.Forget("UnityEditor.DefaultExternalCodeEditor.OpenProject");

            var window = ScriptableObject.CreateInstance<EditorWindow>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            var host = ScriptableObject.CreateInstance<HostView>();
            try
            {
                Assert.Null(window.overlayCanvas);
                Assert.False(inspector.isVisible);
                Assert.Equal(Vector2.zero, host.minSize);
                Assert.Equal(Vector2.zero, host.maxSize);
                Assert.Null(host.actualView);

                var canvas = new OverlayCanvas();
                Assert.Empty(canvas.overlays);
                Assert.False(canvas.overlaysEnabled);
                canvas.OnBeforeSerialize();
                canvas.OnAfterDeserialize();

                var ce = new CodeEditor();
                Assert.Null(ce.CurrentCodeEditor);
                var def = new DefaultExternalCodeEditor();
                Assert.Empty(def.Installations);
                Assert.False(def.TryGetInstallationForPath("/usr/bin/my-editor", out _));
                def.OnGUI();
                def.SyncIfNeeded(Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>(), Array.Empty<string>());
                def.SyncAll();
                def.Initialize("/usr/bin/my-editor");
                Assert.False(def.OpenProject("Assets/Test.cs", 1, 1));

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.overlayCanvas", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.InspectorWindow.isVisible", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.HostView.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.HostView.minSize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.HostView.maxSize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.HostView.actualView", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.overlays", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.overlaysEnabled", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.OnBeforeSerialize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.Overlays.OverlayCanvas.OnAfterDeserialize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.Installations", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.TryGetInstallationForPath", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.OnGUI", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.SyncIfNeeded", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.SyncAll", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.Initialize", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.DefaultExternalCodeEditor.OpenProject", StringComparison.Ordinal));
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
