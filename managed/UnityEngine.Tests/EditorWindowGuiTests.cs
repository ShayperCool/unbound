using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public class GuiProbeWindow : EditorWindow
    {
        public static readonly List<string> Calls = new List<string>();

        void OnEnable() => Calls.Add("OnEnable");
        void OnFocus() => Calls.Add("OnFocus");
        public void CreateGUI() => Calls.Add("CreateGUI:" + (rootVisualElement.panel != null));
    }

    /// <summary>Editor windows' roots, object icons and list drawing as tests/projects/editorwindowgui
    /// measures them on the measured release, and the not-implemented notice of other families.</summary>
    public class EditorWindowGuiTests
    {
        sealed class Capture : ILogHandler
        {
            internal readonly List<string> Lines = new List<string>();
            public void LogException(Exception exception, Object context) => Lines.Add(exception.Message);
            public void LogFormat(LogType logType, Object context, string format, params object[] args) => Lines.Add(string.Format(format, args));
        }

        [Fact]
        public void AShownWindowsRootJoinsAnEditorPanelAndCreateGuiRunsBeforeTheFocus()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            GuiProbeWindow.Calls.Clear();
            var window = ScriptableObject.CreateInstance<GuiProbeWindow>();
            var root = window.rootVisualElement;
            Assert.Same(root, window.rootVisualElement);
            Assert.StartsWith("rootVisualContainer", root.name);
            Assert.Null(root.panel);
            root.Add(new VisualElement { name = "child" });
            window.Show();
            Assert.Equal(new[] { "OnEnable", "CreateGUI:True", "OnFocus" }, GuiProbeWindow.Calls);
            Assert.Equal(ContextType.Editor, root.panel.contextType);
            // A focused window gets no OnFocus again (window.laterFrame).
            window.Focus();
            Assert.Equal(new[] { "OnEnable", "CreateGUI:True", "OnFocus" }, GuiProbeWindow.Calls);
            window.Close();
            Assert.Null(root.panel);
            Assert.Null(root.parent);
            Assert.Equal(1, root.childCount);
        }

        [Fact]
        public void GetWindowWithRectOnlyFocusesAnOpenWindow()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var window = EditorWindow.GetWindow<GuiProbeWindow>("Open");
            try
            {
                var position = window.position;
                var min = window.minSize;
                var max = window.maxSize;
                var rect = new Rect(123, 145, 321, 234);
                Assert.Same(window, EditorWindow.GetWindowWithRect<GuiProbeWindow>(rect, false, "WithRect", true));
                Assert.Same(window, EditorWindow.GetWindowWithRect(typeof(GuiProbeWindow), rect, false, "WithRectType"));
                Assert.Equal(position, window.position);
                Assert.Equal(min, window.minSize);
                Assert.Equal(max, window.maxSize);
                Assert.Equal("Open", window.titleContent.text);
            }
            finally { window.Close(); }
            // A new window takes the rect's size as its size limits.
            var created = EditorWindow.GetWindowWithRect<GuiProbeWindow>(new Rect(10, 20, 300, 200), false, "New");
            try
            {
                Assert.Equal(new Vector2(300, 200), created.minSize);
                Assert.Equal(new Vector2(300, 200), created.maxSize);
                Assert.Equal("New", created.titleContent.text);
            }
            finally { created.Close(); }
        }

        [Fact]
        public void ATexturedPolyLineReadsTheTextureInEveryEvent()
        {
            var previous = Event.current;
            Event.current = new Event { type = EventType.Layout };
            try
            {
                // Unity's C# reads lineTex.height before its repaint check.
                Assert.Throws<NullReferenceException>(() => Handles.DrawAAPolyLine((Texture2D)null, Vector3.zero, Vector3.one));
                Handles.DrawAAPolyLine((Texture2D)null, 2f, Vector3.zero, Vector3.one);
            }
            finally { Event.current = previous; }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void DrawLineReportsUndrawnRepaints(bool thick)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = Unbound.Runtime.MainThreadCheck.Engine();
            var previousEvent = Event.current;
            var previousHandler = Debug.unityLogger.logHandler;
            var previousDepth = Handles.zTest;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Unbound.Runtime.Stubs.Forget("Handles.DrawLine");
            try
            {
                Handles.zTest = Rendering.CompareFunction.LessEqual;
                Event.current = null;
                Assert.Throws<NullReferenceException>(DrawLine);
                Event.current = new Event { type = EventType.Layout };
                DrawLine();
                Assert.Empty(capture.Lines);
                Event.current = new Event { type = EventType.Repaint };
                DrawLine();
                Assert.Equal("Unbound: Handles.DrawLine draws nothing (Unbound draws no handles)", Assert.Single(capture.Lines));
                DrawLine();
                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 256; i++) DrawLine();
                Assert.Equal(0L, GC.GetAllocatedBytesForCurrentThread() - before);
                Assert.Single(capture.Lines);
            }
            finally
            {
                Handles.zTest = previousDepth;
                Event.current = previousEvent;
                Debug.unityLogger.logHandler = previousHandler;
                Unbound.Runtime.Stubs.Forget("Handles.DrawLine");
            }

            void DrawLine()
            {
                if (thick) Handles.DrawLine(Vector3.zero, Vector3.one, 2f);
                else Handles.DrawLine(Vector3.zero, Vector3.one);
            }
        }

        [Fact]
        public void IconsFollowGameObjectMonoScriptAndNonIconableRules()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("icons");
            var go2 = new GameObject("icons-other");
            var cam = go.AddComponent<Camera>();
            var icon = new Texture2D(2, 2) { name = "IconOne" };
            var icon2 = new Texture2D(2, 2) { name = "IconTwo" };
            var tempIcon = new Texture2D(2, 2) { name = "IconTemp" };
            var script = new MonoScript { name = "TestScript" };
            var skin1 = ScriptableObject.CreateInstance<GUISkin>();
            var skin2 = ScriptableObject.CreateInstance<GUISkin>();
            var bareSo = ScriptableObject.CreateInstance<ScriptableObject>();
            var textAsset = new TextAsset("plain");
            var clip = new AnimationClip { name = "Clip" };
            var mesh = new Mesh { name = "Mesh" };
            var capture = new Capture();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            GameObject clone = null;
            try
            {
                Assert.Throws<ArgumentNullException>(() => EditorGUIUtility.GetIconForObject(null));
                Assert.Throws<ArgumentNullException>(() => EditorGUIUtility.SetIconForObject(null, icon));
                Assert.Throws<ArgumentNullException>(() => EditorGUIUtility.SetIconForObject(null, null));

                // GameObject: stored in m_Icon, independent per instance, copied by Instantiate.
                EditorGUIUtility.SetIconForObject(go, icon);
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(go));
                Assert.Null(EditorGUIUtility.GetIconForObject(go2));
                Assert.Same(icon, new SerializedObject(go).FindProperty("m_Icon").objectReferenceValue);
                Assert.Same(icon, AssetPreview.GetMiniThumbnail(go));
                Assert.Same(icon, EditorGUIUtility.ObjectContent(go, typeof(GameObject)).image);

                clone = Object.Instantiate(go);
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(clone));
                EditorGUIUtility.SetIconForObject(clone, null);
                Assert.Null(EditorGUIUtility.GetIconForObject(clone));
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(go));

                // SerializedProperty m_Icon updates GetIconForObject.
                var soGo2 = new SerializedObject(go2);
                soGo2.FindProperty("m_Icon").objectReferenceValue = icon2;
                soGo2.ApplyModifiedPropertiesWithoutUndo();
                Assert.Same(icon2, EditorGUIUtility.GetIconForObject(go2));

                // Destroyed icon texture reads as null and setting a destroyed icon clears prior icon.
                EditorGUIUtility.SetIconForObject(go, tempIcon);
                Assert.Same(tempIcon, EditorGUIUtility.GetIconForObject(go));
                Object.DestroyImmediate(tempIcon);
                Assert.Null(EditorGUIUtility.GetIconForObject(go));
                EditorGUIUtility.SetIconForObject(go, icon);
                EditorGUIUtility.SetIconForObject(go, tempIcon);
                Assert.Null(EditorGUIUtility.GetIconForObject(go));

                // MonoScript: direct set/get/thumbnail/ObjectContent/clear.
                EditorGUIUtility.SetIconForObject(script, icon);
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(script));
                Assert.Same(icon, AssetPreview.GetMiniThumbnail(script));
                Assert.Same(icon, EditorGUIUtility.ObjectContent(script, typeof(MonoScript)).image);
                EditorGUIUtility.SetIconForObject(script, null);
                Assert.Null(EditorGUIUtility.GetIconForObject(script));

                // Built-in concrete ScriptableObject (GUISkin) shares per-type icon; bare ScriptableObject does not.
                EditorGUIUtility.SetIconForObject(skin1, icon);
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(skin1));
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(skin2));
                Assert.Same(icon, AssetPreview.GetMiniThumbnail(skin1));
                Assert.Same(icon, AssetPreview.GetMiniTypeThumbnail(typeof(GUISkin)));
                EditorGUIUtility.SetIconForObject(skin2, null);
                Assert.Null(EditorGUIUtility.GetIconForObject(skin1));

                EditorGUIUtility.SetIconForObject(bareSo, icon);
                Assert.Null(EditorGUIUtility.GetIconForObject(bareSo));

                // Non-iconable Components and Assets silently no-op with zero logs.
                foreach (Object nonIconable in new Object[] { go.transform, cam, textAsset, icon2, clip, mesh })
                {
                    EditorGUIUtility.SetIconForObject(nonIconable, icon);
                    Assert.Null(EditorGUIUtility.GetIconForObject(nonIconable));
                }
                Assert.Empty(capture.Lines);

                // Destroyed target throws MissingReferenceException.
                var target = new GameObject("destroyed");
                Object.DestroyImmediate(target);
                Assert.Throws<MissingReferenceException>(() => EditorGUIUtility.GetIconForObject(target));
                Assert.Throws<MissingReferenceException>(() => EditorGUIUtility.SetIconForObject(target, icon));
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
                EditorGUIUtility.SetIconForObject(skin1, null);
                if (clone != null) Object.DestroyImmediate(clone);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(go2);
                Object.DestroyImmediate(icon);
                Object.DestroyImmediate(icon2);
                Object.DestroyImmediate(script);
                Object.DestroyImmediate(skin1);
                Object.DestroyImmediate(skin2);
                Object.DestroyImmediate(bareSo);
                Object.DestroyImmediate(textAsset);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void ForcedImportOfUnloadedScriptClearsHeldMonoScriptTransientIcon()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string guid = "e1f20000000000000000000000001234";
            const string path = "Assets/HeldScript.cs";
            var script = new MonoScript("", "HeldScript", 0, guid) { IsPersistentAsset = true };
            var icon = new Texture2D(2, 2);
            try
            {
                AssetDatabase.List("[{\"guid\":\"" + guid + "\",\"path\":\"" + path + "\",\"kind\":\"script\"}]");
                Assert.False(AssetDatabaseRuntime.IsLoaded(guid));
                EditorGUIUtility.SetIconForObject(script, icon);
                Assert.Same(icon, EditorGUIUtility.GetIconForObject(script));

                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                Assert.Null(EditorGUIUtility.GetIconForObject(script));
            }
            finally
            {
                MonoScript.ClearAllIconCaches();
                AssetDatabase.Invalidate();
                Object.DestroyImmediate(script);
                Object.DestroyImmediate(icon);
            }
        }

        [Fact]
        public void OtherFamiliesReportIconsWindowsAndListDrawingNotImplemented()
        {
            var capture = new Capture();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            GuiProbeWindow.Calls.Clear();
            try
            {
                using var release = TestRelease.Pin(TestRelease.Unmeasured);
                var go = new GameObject("unmeasured");
                var tex = new Texture2D(2, 2);
                EditorGUIUtility.SetIconForObject(go, tex);
                Assert.Null(go.m_Icon);
                Assert.Null(EditorGUIUtility.GetIconForObject(go));
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(go);
                var window = ScriptableObject.CreateInstance<GuiProbeWindow>();
                window.Show();
                Assert.Null(window.rootVisualElement.panel);
                window.Close();
                var list = new ReorderableList(new List<int> { 1 }, typeof(int));
                bool drawn = false;
                list.drawHeaderCallback = rect => drawn = true;
                list.DoList(new Rect(0, 0, 100, 100));
                Assert.False(drawn);
            }
            finally { Debug.unityLogger.logHandler = previous; }
            Assert.Equal(new[] { "OnEnable" }, GuiProbeWindow.Calls);
            Assert.Contains(capture.Lines, line => line.Contains("EditorGUIUtility.SetIconForObject is not implemented"));
            Assert.Contains(capture.Lines, line => line.Contains("EditorGUIUtility.GetIconForObject is not implemented"));
            Assert.Contains(capture.Lines, line => line.Contains("ReorderableList.DoList is not implemented"));
        }
    }
}
