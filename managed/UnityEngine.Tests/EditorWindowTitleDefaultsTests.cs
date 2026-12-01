using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.UIElements;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class EditorWindowTitleDefaultsTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        [EditorWindowTitle(title = "Custom Title")]
        class TitleOnlyWindow : EditorWindow { }

        sealed class InheritedTitleWindow : TitleOnlyWindow { }

        [EditorWindowTitle(title = "Icon Precedence", icon = "UnityEditor.ConsoleWindow", useTypeNameAsIconName = true)]
        sealed class ExplicitIconWindow : EditorWindow { }

        [EditorWindowTitle(title = "Missing Icon", icon = "NonExistent_Unbound_Test_Icon_404")]
        sealed class MissingIconWindow : EditorWindow { }

        [AttributeUsage(AttributeTargets.Class)]
        sealed class DerivedTitleAttribute : EditorWindowTitleAttribute { }

        [DerivedTitle(title = "Ignored Derived")]
        sealed class DerivedAttrWindow : EditorWindow { }

        sealed class OnEnableTitledWindow : EditorWindow
        {
            void OnEnable() => titleContent = new GUIContent("From OnEnable");
        }

        sealed class OnEnableTooltipOnlyWindow : EditorWindow
        {
            void OnEnable() => titleContent.tooltip = "Tip";
        }

        [EditorWindowTitle(title = "Attr Title", icon = "UnityEditor.ConsoleWindow")]
        sealed class OnEnableTextOnlyAttributedWindow : EditorWindow
        {
            void OnEnable() => titleContent = new GUIContent("Custom Text", "Custom Tip");
        }

        sealed class PlainWindow : EditorWindow { }

        [Fact]
        public void GetLocalizedTitleContentReadsAttributeIconPrecedenceInheritanceAndMissingIconSilently()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                var titled = EditorWindow.GetLocalizedTitleContentFromType(typeof(TitleOnlyWindow));
                Assert.Equal("Custom Title", titled.text);
                Assert.Null(titled.image);

                // Intentional Unbound defensive isolation: returning a fresh GUIContent avoids caller
                // mutations of window.titleContent polluting EditorGUIUtility's shared TrTextContent cache.
                titled.text = "Mutated";
                Assert.Equal("Custom Title", EditorWindow.GetLocalizedTitleContentFromType(typeof(TitleOnlyWindow)).text);

                // Inherited [EditorWindowTitle] is honored.
                var inherited = EditorWindow.GetLocalizedTitleContentFromType(typeof(InheritedTitleWindow));
                Assert.Equal("Custom Title", inherited.text);

                // Explicit attr.icon takes precedence over useTypeNameAsIconName.
                var explicitIcon = EditorWindow.GetLocalizedTitleContentFromType(typeof(ExplicitIconWindow));
                Assert.Equal("Icon Precedence", explicitIcon.text);
                Assert.NotNull(explicitIcon.image);
                Assert.Equal("d_UnityEditor.ConsoleWindow", explicitIcon.image.name);

                // Missing icon falls back to title-only without logging an error or warning.
                var missingIcon = EditorWindow.GetLocalizedTitleContentFromType(typeof(MissingIconWindow));
                Assert.Equal("Missing Icon", missingIcon.text);
                Assert.Null(missingIcon.image);

                // Unity 6000.0 matches exact TypeId == typeof(EditorWindowTitleAttribute), ignoring derived subclasses.
                var derivedAttr = EditorWindow.GetLocalizedTitleContentFromType(typeof(DerivedAttrWindow));
                Assert.Equal(nameof(DerivedAttrWindow), derivedAttr.text);
                Assert.Null(derivedAttr.image);

                var plain = EditorWindow.GetLocalizedTitleContentFromType(typeof(PlainWindow));
                Assert.Equal(nameof(PlainWindow), plain.text);
                Assert.Null(plain.image);

                Assert.Empty(capture.Logs);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void CreateAndGetWindowAssignTitleTextAndImageIndependentlyPreservingTooltip()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var win = EditorWindow.GetWindow<TitleOnlyWindow>();
            var custom = EditorWindow.GetWindow<OnEnableTitledWindow>();
            var tooltipOnly = EditorWindow.GetWindow<OnEnableTooltipOnlyWindow>();
            var textOnlyAttr = EditorWindow.GetWindow<OnEnableTextOnlyAttributedWindow>();
            var overridden = EditorWindow.CreateWindow<OnEnableTitledWindow>("Explicit");
            try
            {
                Assert.Equal("Custom Title", win.titleContent.text);
                Assert.Equal("From OnEnable", custom.titleContent.text);
                Assert.Equal("Explicit", overridden.titleContent.text);

                // OnEnable sets tooltip only -> text still simplifies from full type name to short name, tooltip preserved.
                Assert.Equal(nameof(OnEnableTooltipOnlyWindow), tooltipOnly.titleContent.text);
                Assert.Equal("Tip", tooltipOnly.titleContent.tooltip);

                // OnEnable sets text + tooltip on attributed icon window -> text & tooltip preserved, icon filled from attribute.
                Assert.Equal("Custom Text", textOnlyAttr.titleContent.text);
                Assert.Equal("Custom Tip", textOnlyAttr.titleContent.tooltip);
                Assert.NotNull(textOnlyAttr.titleContent.image);
                Assert.Equal("d_UnityEditor.ConsoleWindow", textOnlyAttr.titleContent.image.name);
            }
            finally
            {
                overridden.Close();
                textOnlyAttr.Close();
                tooltipOnly.Close();
                custom.Close();
                win.Close();
            }
        }

        [Fact]
        public void BuiltInEditorWindowsInitializeTitlePositionDepthAntiAliasingAndEventFlags()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var console = ScriptableObject.CreateInstance<ConsoleWindow>();
            var game = ScriptableObject.CreateInstance<GameView>();
            var inspector = ScriptableObject.CreateInstance<InspectorWindow>();
            var scene = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Equal(new Rect(200f, 200f, 800f, 400f), console.position);
                Assert.Equal("Console", console.titleContent.text);
                Assert.NotNull(console.titleContent.image);
                Assert.Equal("d_UnityEditor.ConsoleWindow", console.titleContent.image.name);
                Assert.True(console.wantsLessLayoutEvents);
                Assert.False(console.autoRepaintOnSceneChange);

                Assert.Equal("Game", game.titleContent.text);
                Assert.NotNull(game.titleContent.image);
                Assert.Equal("d_UnityEditor.GameView", game.titleContent.image.name);
                Assert.True(game.autoRepaintOnSceneChange);
                Assert.True(game.wantsLessLayoutEvents);

                Assert.Equal("Inspector", inspector.titleContent.text);
                Assert.NotNull(inspector.titleContent.image);
                Assert.Equal("d_UnityEditor.InspectorWindow", inspector.titleContent.image.name);
                Assert.Equal(4, inspector.GetAntiAliasing());
                Assert.False(inspector.wantsLessLayoutEvents);

                Assert.Equal("Scene", scene.titleContent.text);
                Assert.NotNull(scene.titleContent.image);
                Assert.Equal("d_UnityEditor.SceneView", scene.titleContent.image.name);
                Assert.Equal(32, scene.depthBufferBits);
                Assert.True(scene.autoRepaintOnSceneChange);
                Assert.True(scene.wantsLessLayoutEvents);
                Assert.True(scene.wantsMouseMove);
                Assert.True(scene.wantsMouseEnterLeaveWindow);
            }
            finally
            {
                Object.DestroyImmediate(console);
                Object.DestroyImmediate(game);
                Object.DestroyImmediate(inspector);
                Object.DestroyImmediate(scene);
            }
        }

        [Fact]
        public void UnmeasuredReleasePreservesBaseDefaultsAndEmitsStubNotices()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Unbound.Runtime.Stubs.Forget("UnityEditor.ConsoleWindow.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.GameView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.InspectorWindow.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SceneView.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.PropertyEditor.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.SearchableEditorWindow.OnEnable");
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.GetLocalizedTitleContent");
            Unbound.Runtime.Stubs.Forget("UnityEditor.EditorWindow.GetLocalizedTitleContentFromType");
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            ConsoleWindow console = null;
            GameView game = null;
            InspectorWindow inspector = null;
            SceneView scene = null;
            PropertyEditor propEditor = null;
            SearchableEditorWindow searchable = null;
            ConsoleWindow openedConsole = null;
            try
            {
                console = ScriptableObject.CreateInstance<ConsoleWindow>();
                game = ScriptableObject.CreateInstance<GameView>();
                inspector = ScriptableObject.CreateInstance<InspectorWindow>();
                scene = ScriptableObject.CreateInstance<SceneView>();
                propEditor = ScriptableObject.CreateInstance<PropertyEditor>();
                searchable = ScriptableObject.CreateInstance<SearchableEditorWindow>();

                Assert.Equal(new Rect(100f, 100f, 400f, 300f), console.position);
                Assert.Equal("", console.titleContent.text);
                Assert.Null(console.titleContent.image);
                Assert.False(console.wantsLessLayoutEvents);

                Assert.Equal("", game.titleContent.text);
                Assert.Null(game.titleContent.image);
                Assert.False(game.autoRepaintOnSceneChange);
                Assert.False(game.wantsLessLayoutEvents);

                Assert.Equal("", inspector.titleContent.text);
                Assert.Null(inspector.titleContent.image);
                Assert.Equal(1, inspector.GetAntiAliasing());

                Assert.Equal("", scene.titleContent.text);
                Assert.Null(scene.titleContent.image);
                Assert.Equal(0, scene.depthBufferBits);
                Assert.False(scene.autoRepaintOnSceneChange);
                Assert.False(scene.wantsLessLayoutEvents);
                Assert.False(scene.wantsMouseMove);
                Assert.False(scene.wantsMouseEnterLeaveWindow);

                // Non-icon GetLocalizedTitleContent* calls return default and emit stub notices on unmeasured families.
                Assert.Null(console.GetLocalizedTitleContent());
                Assert.Null(EditorWindow.GetLocalizedTitleContentFromType(typeof(TitleOnlyWindow)));

                // EditorWindow.Create retains prior type.Name fallback on unmeasured families.
                openedConsole = EditorWindow.GetWindow<ConsoleWindow>();
                Assert.Equal(nameof(ConsoleWindow), openedConsole.titleContent.text);

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.ConsoleWindow.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.GameView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.InspectorWindow.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SceneView.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.PropertyEditor.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.SearchableEditorWindow.OnEnable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.GetLocalizedTitleContent", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEditor.EditorWindow.GetLocalizedTitleContentFromType", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                if (openedConsole != null) openedConsole.Close();
                if (searchable != null) Object.DestroyImmediate(searchable);
                if (propEditor != null) Object.DestroyImmediate(propEditor);
                if (scene != null) Object.DestroyImmediate(scene);
                if (inspector != null) Object.DestroyImmediate(inspector);
                if (game != null) Object.DestroyImmediate(game);
                if (console != null) Object.DestroyImmediate(console);
            }
        }
    }
}
