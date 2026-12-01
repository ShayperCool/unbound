using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class EditorWindowTitleDefaultsTests
    {
        [EditorWindowTitle(title = "Custom Title")]
        sealed class TitleOnlyWindow : EditorWindow { }

        sealed class OnEnableTitledWindow : EditorWindow
        {
            void OnEnable() => titleContent = new GUIContent("From OnEnable");
        }

        sealed class PlainWindow : EditorWindow { }

        [Fact]
        public void GetLocalizedTitleContentReadsAttributeTitleAndFallsBackToTypeName()
        {
            var titled = EditorWindow.GetLocalizedTitleContentFromType(typeof(TitleOnlyWindow));
            Assert.Equal("Custom Title", titled.text);
            Assert.Null(titled.image);

            // Mutating one returned GUIContent does not pollute subsequent calls or EditorGUIUtility's cache.
            titled.text = "Mutated";
            Assert.Equal("Custom Title", EditorWindow.GetLocalizedTitleContentFromType(typeof(TitleOnlyWindow)).text);

            var plain = EditorWindow.GetLocalizedTitleContentFromType(typeof(PlainWindow));
            Assert.Equal("PlainWindow", plain.text);
            Assert.Null(plain.image);

            // GetWindow without explicit title uses [EditorWindowTitle] and preserves OnEnable-assigned titles.
            var win = EditorWindow.GetWindow<TitleOnlyWindow>();
            var custom = EditorWindow.GetWindow<OnEnableTitledWindow>();
            var overridden = EditorWindow.CreateWindow<OnEnableTitledWindow>("Explicit");
            try
            {
                Assert.Equal("Custom Title", win.titleContent.text);
                Assert.Equal("From OnEnable", custom.titleContent.text);
                Assert.Equal("Explicit", overridden.titleContent.text);
            }
            finally
            {
                overridden.Close();
                custom.Close();
                win.Close();
            }
        }

        [Fact]
        public void BuiltInEditorWindowsInitializeTitlePositionDepthAndEventFlags()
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
        public void UnmeasuredReleasePreservesBaseWindowConstructorDefaults()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var console = ScriptableObject.CreateInstance<ConsoleWindow>();
            var game = ScriptableObject.CreateInstance<GameView>();
            var scene = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                Assert.Equal(new Rect(100f, 100f, 400f, 300f), console.position);
                Assert.Null(console.titleContent.image);
                Assert.False(game.autoRepaintOnSceneChange);
                Assert.Equal(0, scene.depthBufferBits);
            }
            finally
            {
                Object.DestroyImmediate(console);
                Object.DestroyImmediate(game);
                Object.DestroyImmediate(scene);
            }
        }
    }
}
