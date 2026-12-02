#pragma warning disable CS0618
using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for non-visual Editor GUI, Handles, HandleUtility, EditorStyles,
    /// and drawer helpers (measured on Unity 6000.0.71f1 by <c>tests/projects/editorguirest</c>).</summary>
    [Collection("EditorState")]
    public sealed class EditorGuiRestTests : IDisposable
    {
        sealed class TestData : ScriptableObject
        {
            public string labelText = "hello";
        }

        sealed class TestBehaviour : MonoBehaviour { }

        sealed class TestPropertyDrawer : PropertyDrawer { }

        sealed class TestDecoratorDrawer : DecoratorDrawer { }

        sealed class LogCapture : ILogHandler
        {
            internal readonly List<string> Messages = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Messages.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Messages.Add(exception.Message);
        }

        readonly ILogHandler m_PrevLog = Debug.unityLogger.logHandler;
        readonly LogCapture m_Logs = new LogCapture();
        readonly List<Object> m_Created = new List<Object>();
        readonly bool m_PrevSnap = EditorSnapSettings.snapEnabled;
        readonly bool m_PrevGrid = EditorSnapSettings.gridSnapEnabled;
        readonly Tool m_PrevTool = Tools.current;
        readonly PivotRotation m_PrevPivotRot = Tools.pivotRotation;
        readonly Matrix4x4 m_PrevMatrix = Handles.matrix;

        public EditorGuiRestTests()
        {
            Debug.unityLogger.logHandler = m_Logs;
        }

        public void Dispose()
        {
            Debug.unityLogger.logHandler = m_PrevLog;
            EditorSnapSettings.snapEnabled = m_PrevSnap;
            EditorSnapSettings.gridSnapEnabled = m_PrevGrid;
            Tools.current = m_PrevTool;
            Tools.pivotRotation = m_PrevPivotRot;
            Handles.matrix = m_PrevMatrix;
            Camera.SetupCurrent(null);
            EditorStyles.SetHelpBoxForTests(null);
            for (int i = m_Created.Count - 1; i >= 0; i--)
            {
                var obj = m_Created[i];
                if (obj != null)
                    Object.DestroyImmediate(obj, true);
            }
        }

        T Track<T>(T obj) where T : Object
        {
            m_Created.Add(obj);
            return obj;
        }

        static void GuiPass(Event ev, Action body)
        {
            var prev = Event.current;
            Event.current = ev;
            GUIUtility.BeginGUI(0, 720, 1);
            GUI.ResetState();
            try { body(); }
            finally
            {
                GUIUtility.EndGUI(1);
                Event.current = prev;
            }
        }

        [Fact]
        public void GameViewSizeReturnsDefault640x480AndLogsIgnoredWhenPlayModeViewOpen()
        {
            if (!TestRelease.RunMeasured) return;
            Stubs.Forget("UnityEditor.PlayModeView.GetMainPlayModeViewTargetSize (open window)");
            Assert.False(EditorWindow.HasOpenInstances<PlayModeView>());
            m_Logs.Messages.Clear();
            Assert.Equal(new Vector2(640f, 480f), PlayModeView.GetMainPlayModeViewTargetSize());
            Assert.Equal(new Vector2(640f, 480f), Handles.GetMainGameViewSize());
            Assert.DoesNotContain(m_Logs.Messages, m => m.Contains("GetMainPlayModeViewTargetSize"));

            var gv = EditorWindow.GetWindow<GameView>();
            try
            {
                Assert.True(EditorWindow.HasOpenInstances<PlayModeView>());
                m_Logs.Messages.Clear();
                Assert.Equal(new Vector2(640f, 480f), Handles.GetMainGameViewSize());
                Assert.Contains(m_Logs.Messages, m => m.Contains("GetMainPlayModeViewTargetSize (open window)"));
            }
            finally
            {
                gv.Close();
                Stubs.Forget("UnityEditor.PlayModeView.GetMainPlayModeViewTargetSize (open window)");
            }
        }

        [Fact]
        public void SnapValueRespectsIncrementalSnapActiveAcrossAllOverloads()
        {
            if (!TestRelease.RunMeasured) return;

            EditorSnapSettings.snapEnabled = false;
            EditorSnapSettings.gridSnapEnabled = false;
            Assert.Equal(1.3f, Handles.SnapValue(1.3f, 0.5f));
            Assert.Equal(new Vector2(1.26f, -2.74f), Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f)));
            Assert.Equal(new Vector3(1.26f, -2.74f, 0.49f), Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f)));

            EditorSnapSettings.snapEnabled = true;
            Assert.Equal(1.5f, Handles.SnapValue(1.3f, 0.5f));
            Assert.Equal(-1.5f, Handles.SnapValue(-1.3f, 0.5f));
            Assert.Equal(0f, Handles.SnapValue(0.25f, 0.5f));
            Assert.Equal(1.3f, Handles.SnapValue(1.3f, 0f));
            Assert.Equal(new Vector2(1.5f, -3f), Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f)));
            Assert.Equal(new Vector3(1.5f, -3f, 0.5f), Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f)));
            Assert.Equal(new Vector3(1.5f, -2.74f, 0f), Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 0f, 1f)));

            // Divergent control: Global + Move + gridSnapEnabled sets gridSnapActive = true and
            // incrementalSnapActive = false while snapEnabled = true, so SnapValue must NOT snap.
            Tools.pivotRotation = PivotRotation.Global;
            Tools.current = Tool.Move;
            EditorSnapSettings.snapEnabled = true;
            EditorSnapSettings.gridSnapEnabled = true;
            Assert.True(EditorSnapSettings.gridSnapActive);
            Assert.False(EditorSnapSettings.incrementalSnapActive);
            Assert.Equal(1.3f, Handles.SnapValue(1.3f, 0.5f));
            Assert.Equal(new Vector2(1.26f, -2.74f), Handles.SnapValue(new Vector2(1.26f, -2.74f), new Vector2(0.5f, 1f)));
            Assert.Equal(new Vector3(1.26f, -2.74f, 0.49f), Handles.SnapValue(new Vector3(1.26f, -2.74f, 0.49f), new Vector3(0.5f, 1f, 0.25f)));
        }

        [Fact]
        public void CanCacheInspectorGuiReturnsMeasuredConstants()
        {
            if (!TestRelease.RunMeasured) return;
            var so = new SerializedObject(Track(ScriptableObject.CreateInstance<TestData>()));
            var prop = so.FindProperty("labelText");
            var pd = new TestPropertyDrawer();
            var dd = new TestDecoratorDrawer();

            Assert.True(pd.CanCacheInspectorGUI(prop));
            Assert.True(pd.CanCacheInspectorGUI(null));
            Assert.True(dd.CanCacheInspectorGUI());
            Assert.False(EditorGUI.CanCacheInspectorGUI(prop));
            Assert.False(EditorGUI.CanCacheInspectorGUI(null));
        }

        [Fact]
        public void EditorStylesFontsKnobSizesAndAliasesMatchMeasured6000_0()
        {
            if (!TestRelease.RunMeasured) return;
            var stdF = EditorStyles.standardFont;
            var boldF = EditorStyles.boldFont;
            var miniF = EditorStyles.miniFont;
            var miniBoldF = EditorStyles.miniBoldFont;

            Assert.Equal("Inter-Regular", stdF.name);
            Assert.Equal("Inter-SemiBold", boldF.name);
            Assert.Equal("Inter-Small", miniF.name);
            Assert.Equal("Inter-SemiBold", miniBoldF.name);
            Assert.Same(boldF, miniBoldF);
            Assert.NotSame(stdF, boldF);
            Assert.NotSame(stdF, miniF);

            Assert.Equal(new Vector2(40f, 40f), EditorStyles.knobSize);
            Assert.Equal(new Vector2(29f, 29f), EditorStyles.miniKnobSize);
            Assert.Same(EditorStyles.label, EditorStyles.structHeadingLabel);
            Assert.Same(GUIStyle.none, EditorStyles.foldoutSelected);

            // helpBoxLabel copies from helpBox on every read, preserving instance identity and clearing backgrounds.
            var bgTex = Track(new Texture2D(2, 2));
            var baseHelpBox = new GUIStyle
            {
                name = "HelpBox",
                fontSize = 10,
                alignment = TextAnchor.MiddleLeft,
                wordWrap = true,
            };
            baseHelpBox.normal.background = bgTex;
            baseHelpBox.onNormal.background = bgTex;
            EditorStyles.SetHelpBoxForTests(baseHelpBox);

            var hbl1 = EditorStyles.helpBoxLabel;
            Assert.Equal("HelpBoxLabel", hbl1.name);
            Assert.Equal(10, hbl1.fontSize);
            Assert.Equal(TextAnchor.MiddleLeft, hbl1.alignment);
            Assert.Null(hbl1.normal.background);
            Assert.Null(hbl1.onNormal.background);

            // Mutating helpBoxLabel is reset on the next read, and helpBox edits propagate.
            hbl1.fontSize = 20;
            hbl1.alignment = TextAnchor.LowerRight;
            hbl1.name = "Tmp";
            hbl1.hover.background = bgTex;
            baseHelpBox.fontSize = 14;
            var hbl2 = EditorStyles.helpBoxLabel;
            Assert.Same(hbl1, hbl2);
            Assert.Equal("HelpBoxLabel", hbl2.name);
            Assert.Equal(14, hbl2.fontSize);
            Assert.Equal(TextAnchor.MiddleLeft, hbl2.alignment);
            Assert.Null(hbl2.hover.background);

            // Setting scaledBackgrounds clones caller arrays so CopyFrom does not mutate them in place.
            var texA = Track(new Texture2D(2, 2));
            var texB = Track(new Texture2D(2, 2));
            var sharedArr = new[] { texA };
            hbl2.normal.scaledBackgrounds = sharedArr;
            baseHelpBox.normal.scaledBackgrounds = new[] { texB };
            var hbl3 = EditorStyles.helpBoxLabel;
            Assert.Same(texA, sharedArr[0]);
            Assert.Same(texB, hbl3.normal.scaledBackgrounds[0]);
        }

        [Fact]
        public void DistanceToDiamondMeasuresInsideOutsideAndHandlesMatrix()
        {
            if (!TestRelease.RunMeasured) return;
            // Without a Camera.current, GuiPoint maps world XY directly to GUI XY.
            Camera.SetupCurrent(null);
            Handles.matrix = Matrix4x4.identity;

            // Diamond of radius 10 centered at (0, 0) has vertices (±10, 0), (0, ±10).
            Assert.Equal(0f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 10f, Vector2.zero), 4);
            Assert.Equal(0f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 10f, new Vector2(4f, 4f)), 4);
            Assert.Equal(5f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 10f, new Vector2(15f, 0f)), 4);
            Assert.Equal(5f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, -10f, new Vector2(15f, 0f)), 4);
            Assert.Equal(15f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 0f, new Vector2(15f, 0f)), 4);

            // DistanceToDiamond uses Event.current.mousePosition.
            GuiPass(new Event { type = EventType.MouseMove, mousePosition = new Vector2(15f, 0f) }, () =>
            {
                Assert.Equal(5f, HandleUtility.DistanceToDiamond(Vector3.zero, Quaternion.identity, 10f), 4);
            });

            // Handles.matrix translation shifts the diamond center.
            Handles.matrix = Matrix4x4.Translate(new Vector3(5f, 0f, 0f));
            Assert.Equal(0f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 10f, new Vector2(15f, 0f)), 4);
            Assert.Equal(5f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 10f, new Vector2(20f, 0f)), 4);
        }

        [Fact]
        public void IsGizmosAllowedForObjectMatchesUnity6000_0Rules()
        {
            if (!TestRelease.RunMeasured) return;
            var camGo = Track(new GameObject("Cam"));
            var cam = camGo.AddComponent<Camera>();
            var activeGo = Track(new GameObject("ActiveGo"));
            var inactiveGo = Track(new GameObject("InactiveGo"));
            inactiveGo.SetActive(false);
            var hideGo = Track(new GameObject("HideGo") { hideFlags = HideFlags.HideAndDontSave });
            var destroyedGo = new GameObject("DestroyedGo");
            Object.DestroyImmediate(destroyedGo);

            var activeBeh = activeGo.AddComponent<TestBehaviour>();
            var inactiveBeh = inactiveGo.AddComponent<TestBehaviour>();
            var so = Track(ScriptableObject.CreateInstance<TestData>());
            var skin = Track(ScriptableObject.CreateInstance<GUISkin>());
            var tex = Track(new Texture2D(2, 2));
            var mesh = Track(new Mesh());

            GuiPass(new Event { type = EventType.Repaint }, () =>
            {
                Handles.SetCamera(cam);
                Assert.Same(cam, Camera.current);

                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(null));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(destroyedGo));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeGo));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(inactiveGo));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(hideGo));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeGo.transform));
                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(inactiveGo.transform));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(hideGo.transform));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(inactiveBeh));
                activeBeh.enabled = false;
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                activeBeh.enabled = true;

                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(so));
                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(skin));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(tex));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(mesh));

                // Layer culling does not disable gizmos; scene culling mask mismatch does for components only.
                activeGo.layer = 5;
                cam.cullingMask = ~(1 << 5);
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                cam.cullingMask = -1;

                cam.overrideSceneCullingMask = 1UL << 50;
                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(activeGo.transform));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeGo));
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(tex));
                cam.overrideSceneCullingMask = 0UL;

                // SceneVisibilityManager hidden state hides component gizmos when enableSceneVisibility is true.
                SceneVisibilityManager.instance.Hide(activeGo, false);
                bool prevVis = SceneVisibilityManager.instance.enableSceneVisibility;
                try
                {
                    Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                    SceneVisibilityManager.instance.enableSceneVisibility = false;
                    Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                }
                finally
                {
                    SceneVisibilityManager.instance.enableSceneVisibility = prevVis;
                    SceneVisibilityManager.instance.Show(activeGo, false);
                }
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));

                // Destroyed component returns true.
                var destroyedComp = activeGo.AddComponent<TestBehaviour>();
                Object.DestroyImmediate(destroyedComp);
                Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(destroyedComp));

                // Camera.scene set to a preview scene overrides cam.gameObject.sceneCullingMask.
                var previewScene = EditorSceneManager.NewPreviewScene();
                var previewGo = Track(new GameObject("PreviewGo"));
                EditorSceneManager.MoveGameObjectToScene(previewGo, previewScene);
                var prevCamScene = cam.scene;
                try
                {
                    cam.scene = previewScene;
                    Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                    Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(previewGo.transform));
                }
                finally
                {
                    cam.scene = prevCamScene;
                    EditorSceneManager.ClosePreviewScene(previewScene);
                }

                // Null Camera.current skips the camera culling mask check with a loud Stubs.Ignored notice.
                Camera.SetupCurrent(null);
                Stubs.Forget("UnityEditor.EditorGUIUtility.IsGizmosAllowedForObject (null Camera.current)");
                m_Logs.Messages.Clear();
                try
                {
                    Assert.True(EditorGUIUtility.IsGizmosAllowedForObject(activeBeh));
                    Assert.Contains(m_Logs.Messages, m => m.Contains("IsGizmosAllowedForObject (null Camera.current)"));
                    Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(inactiveBeh));
                }
                finally
                {
                    Stubs.Forget("UnityEditor.EditorGUIUtility.IsGizmosAllowedForObject (null Camera.current)");
                }
            });
        }

        [Fact]
        public void CycleButtonGuiClampsAndLayoutThrowsOutOfRangeAndBothCycleOnClick()
        {
            if (!TestRelease.RunMeasured) return;
            var opts = new[] { new GUIContent("A"), new GUIContent("B"), new GUIContent("C") };
            var style = new GUIStyle { fixedWidth = 80f, fixedHeight = 20f };
            var rect = new Rect(10, 10, 80, 20);

            // Passive out-of-range behavior
            GuiPass(new Event { type = EventType.Repaint }, () =>
            {
                GUI.changed = false;
                Assert.Equal(1, EditorGUI.CycleButton(rect, 1, opts, style));
                Assert.False(GUI.changed);

                GUI.changed = false;
                Assert.Equal(0, EditorGUI.CycleButton(rect, -1, opts, style));
                Assert.True(GUI.changed);

                GUI.changed = false;
                Assert.Equal(0, EditorGUI.CycleButton(rect, 5, opts, style));
                Assert.True(GUI.changed);

                Assert.Throws<IndexOutOfRangeException>(() => EditorGUILayout.CycleButton(-1, opts, style));
                Assert.Throws<IndexOutOfRangeException>(() => EditorGUILayout.CycleButton(5, opts, style));
            });

            // Click cycling 0 -> 1 -> 2 -> 0 on EditorGUI.CycleButton
            int sel = 0;
            for (int step = 0; step < 3; step++)
            {
                int expected = (step + 1) % 3;
                GuiPass(new Event { type = EventType.MouseDown, mousePosition = rect.center, button = 0 }, () =>
                {
                    sel = EditorGUI.CycleButton(rect, sel, opts, style);
                });
                GuiPass(new Event { type = EventType.MouseUp, mousePosition = rect.center, button = 0 }, () =>
                {
                    GUI.changed = false;
                    sel = EditorGUI.CycleButton(rect, sel, opts, style);
                    Assert.Equal(expected, sel);
                    Assert.True(GUI.changed);
                });
            }
            Assert.Equal(0, sel);

            // Click cycling 0 -> 1 -> 2 -> 0 on EditorGUILayout.CycleButton
            int layoutSel = 0;
            Rect btnRect = default;
            for (int step = 0; step < 3; step++)
            {
                int expected = (step + 1) % 3;
                GuiPass(new Event { type = EventType.Layout }, () =>
                {
                    layoutSel = EditorGUILayout.CycleButton(layoutSel, opts, style, GUILayout.Width(80f), GUILayout.Height(20f));
                });
                GuiPass(new Event { type = EventType.Repaint }, () =>
                {
                    layoutSel = EditorGUILayout.CycleButton(layoutSel, opts, style, GUILayout.Width(80f), GUILayout.Height(20f));
                    btnRect = GUILayoutUtility.GetLastRect();
                });
                GuiPass(new Event { type = EventType.MouseDown, mousePosition = btnRect.center, button = 0 }, () =>
                {
                    layoutSel = EditorGUILayout.CycleButton(layoutSel, opts, style, GUILayout.Width(80f), GUILayout.Height(20f));
                });
                GuiPass(new Event { type = EventType.MouseUp, mousePosition = btnRect.center, button = 0 }, () =>
                {
                    GUI.changed = false;
                    layoutSel = EditorGUILayout.CycleButton(layoutSel, opts, style, GUILayout.Width(80f), GUILayout.Height(20f));
                    Assert.Equal(expected, layoutSel);
                    Assert.True(GUI.changed);
                });
            }
            Assert.Equal(0, layoutSel);
        }

        [Fact]
        public void DelayedTextFieldLayoutOverloadsUpdateLastRectAndPreserveValue()
        {
            if (!TestRelease.RunMeasured) return;
            var so = new SerializedObject(Track(ScriptableObject.CreateInstance<TestData>()));
            var prop = so.FindProperty("labelText");
            var customStyle = new GUIStyle { fixedHeight = 18f };

            GuiPass(new Event { type = EventType.Layout }, () =>
            {
                EditorGUILayout.DelayedTextField(prop);
                EditorGUILayout.DelayedTextField(prop, new GUIContent("Label"));
                EditorGUILayout.DelayedTextField(prop, new GUIContent("Styled"), customStyle, GUILayout.Width(120f));
            });

            Rect r1 = default, r2 = default, r3 = default;
            GuiPass(new Event { type = EventType.Repaint }, () =>
            {
                EditorGUILayout.DelayedTextField(prop);
                r1 = EditorGUILayout.s_LastRect;

                EditorGUILayout.DelayedTextField(prop, new GUIContent("Label"));
                r2 = EditorGUILayout.s_LastRect;

                EditorGUILayout.DelayedTextField(prop, new GUIContent("Styled"), customStyle, GUILayout.Width(120f));
                r3 = EditorGUILayout.s_LastRect;
            });

            Assert.Equal("hello", prop.stringValue);
            Assert.Equal(18f, r1.height);
            Assert.Equal(18f, r2.height);
            Assert.Equal(120f, r3.width);
            Assert.Equal(18f, r3.height);
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplementedForAllMembers()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            foreach (var name in new[]
            {
                "UnityEditor.PlayModeView.GetMainPlayModeViewTargetSize",
                "UnityEditor.Handles.GetMainGameViewSize",
                "UnityEditor.Handles.SnapValue",
                "UnityEditor.HandleUtility.DistanceToDiamond",
                "UnityEditor.HandleUtility.DistanceToDiamondInternal",
                "UnityEditor.EditorGUIUtility.IsGizmosAllowedForObject",
                "UnityEditor.EditorStyles.boldFont",
                "UnityEditor.EditorStyles.miniFont",
                "UnityEditor.EditorStyles.miniBoldFont",
                "UnityEditor.EditorStyles.structHeadingLabel",
                "UnityEditor.EditorStyles.miniTextField",
                "UnityEditor.EditorStyles.toggleGroup",
                "UnityEditor.EditorStyles.frameBox",
                "UnityEditor.EditorStyles.foldoutSelected",
                "UnityEditor.EditorStyles.helpBoxLabel",
                "UnityEditor.EditorStyles.knobSize",
                "UnityEditor.EditorStyles.miniKnobSize",
                "UnityEditor.PropertyDrawer.CanCacheInspectorGUI",
                "UnityEditor.DecoratorDrawer.CanCacheInspectorGUI",
                "UnityEditor.EditorGUI.CanCacheInspectorGUI",
                "UnityEditor.EditorGUI.CycleButton",
                "UnityEditor.EditorGUILayout.CycleButton",
                "UnityEditor.EditorGUILayout.DelayedTextField",
            })
                Stubs.Forget(name);
            var so = new SerializedObject(Track(ScriptableObject.CreateInstance<TestData>()));
            var prop = so.FindProperty("labelText");
            var pd = new TestPropertyDrawer();
            var dd = new TestDecoratorDrawer();
            var opts = new[] { new GUIContent("A") };
            var style = new GUIStyle();

            Assert.Equal(Vector2.zero, PlayModeView.GetMainPlayModeViewTargetSize());
            Assert.Equal(Vector2.zero, Handles.GetMainGameViewSize());
            Assert.Equal(0f, Handles.SnapValue(1.3f, 0.5f));
            Assert.Equal(Vector2.zero, Handles.SnapValue(Vector2.one, Vector2.one));
            Assert.Equal(Vector3.zero, Handles.SnapValue(Vector3.one, Vector3.one));
            Assert.Equal(0f, HandleUtility.DistanceToDiamond(Vector3.zero, Quaternion.identity, 1f));
            Assert.Equal(0f, HandleUtility.DistanceToDiamondInternal(Vector3.zero, Quaternion.identity, 1f, Vector2.zero));
            Assert.False(EditorGUIUtility.IsGizmosAllowedForObject(null));

            Assert.Null(EditorStyles.boldFont);
            Assert.Null(EditorStyles.miniFont);
            Assert.Null(EditorStyles.miniBoldFont);
            Assert.Null(EditorStyles.structHeadingLabel);
            Assert.Null(EditorStyles.miniTextField);
            Assert.Null(EditorStyles.toggleGroup);
            Assert.Null(EditorStyles.frameBox);
            Assert.Null(EditorStyles.foldoutSelected);
            Assert.Null(EditorStyles.helpBoxLabel);
            Assert.Equal(Vector2.zero, EditorStyles.knobSize);
            Assert.Equal(Vector2.zero, EditorStyles.miniKnobSize);

            Assert.False(pd.CanCacheInspectorGUI(prop));
            Assert.False(dd.CanCacheInspectorGUI());
            Assert.False(EditorGUI.CanCacheInspectorGUI(prop));

            Assert.Equal(0, EditorGUI.CycleButton(new Rect(0, 0, 50, 20), 0, opts, style));
            Assert.Equal(0, EditorGUILayout.CycleButton(0, opts, style));
            EditorGUILayout.DelayedTextField(prop);
            EditorGUILayout.DelayedTextField(prop, new GUIContent("L"));
            EditorGUILayout.DelayedTextField(prop, new GUIContent("L"), style);

            Assert.Contains(m_Logs.Messages, m => m.Contains("PlayModeView.GetMainPlayModeViewTargetSize"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("Handles.GetMainGameViewSize"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("Handles.SnapValue"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("HandleUtility.DistanceToDiamond "));
            Assert.Contains(m_Logs.Messages, m => m.Contains("HandleUtility.DistanceToDiamondInternal "));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorGUIUtility.IsGizmosAllowedForObject"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.boldFont"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.miniFont"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.miniBoldFont"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.structHeadingLabel"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.miniTextField"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.toggleGroup"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.frameBox"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.foldoutSelected"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.helpBoxLabel"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.knobSize"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorStyles.miniKnobSize"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("PropertyDrawer.CanCacheInspectorGUI"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("DecoratorDrawer.CanCacheInspectorGUI"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorGUI.CanCacheInspectorGUI"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorGUI.CycleButton"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorGUILayout.CycleButton"));
            Assert.Contains(m_Logs.Messages, m => m.Contains("EditorGUILayout.DelayedTextField"));
        }
    }
}
