using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorToolsUtilsTests
    {
        sealed class HelperSO : ScriptableObject { }
        sealed class SingleEd : Editor { }

        [CanEditMultipleObjects]
        class MultiBaseEd : Editor { }
        sealed class MultiDerivedEd : MultiBaseEd { }

        sealed class TestPropertyView : IPropertyView
        {
            public InspectorMode inspectorMode { get; set; }
            public UnityEngine.UIElements.IMGUIContainer CreateIMGUIContainer(Action headerOnGUI, string v) => null;
            public bool WasEditorVisible(Editor[] editors, int editorIndex, Object target) => false;
            public bool ShouldCullEditor(Editor[] editors, int editorIndex) => false;
            public void Repaint() { }
            public void UnsavedChangesStateChanged(Editor editor, bool value) { }
            public ActiveEditorTracker tracker => null;
            public System.Collections.Generic.HashSet<int> editorsWithImportedObjectLabel => new System.Collections.Generic.HashSet<int>();
            public Editor lastInteractedEditor { get; set; }
            public GUIView parent => null;
            public EditorDragging editorDragging => null;
        }

        static int StubHits(string id) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == id).Value;

        [Fact]
        public void AssetsMenuUtilityResolvesAll18ScriptTemplatesAndRejectsOutOfRange()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            for (int i = 0; i < (int)ScriptTemplate.Count; i++)
            {
                string path = AssetsMenuUtility.GetScriptTemplatePath((ScriptTemplate)i);
                Assert.Contains("Resources/ScriptTemplates/", path);
                Assert.EndsWith(".txt", path);
            }
            Assert.Equal(string.Empty, AssetsMenuUtility.GetScriptTemplatePath(ScriptTemplate.Count));
            Assert.Equal(string.Empty, AssetsMenuUtility.GetScriptTemplatePath((ScriptTemplate)(-1)));
            Assert.False(AssetsMenuUtility.SelectionHasImmutable());
        }

        [Fact]
        public void TransformUtilsAndSelectionConstrainProportionsMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go1 = new GameObject("TU1");
            var go2 = new GameObject("TU2");
            var so = ScriptableObject.CreateInstance<HelperSO>();
            try
            {
                var t1 = go1.transform;
                var t2 = go2.transform;

                TransformUtils.SetInspectorRotation(t1, new Vector3(370f, -45f, 725f));
                var rot = TransformUtils.GetInspectorRotation(t1);
                Assert.Equal(370f, rot.x, 2);
                Assert.Equal(-45f, rot.y, 2);
                Assert.Equal(725f, rot.z, 2);

                t1.rotationOrder = RotationOrder.OrderYXZ;
                TransformUtils.SetInspectorRotation(t1, new Vector3(30f, 60f, 90f));
                var yxz = TransformUtils.GetInspectorRotation(t1);
                Assert.Equal(30f, yxz.x, 2);
                Assert.Equal(60f, yxz.y, 2);
                Assert.Equal(90f, yxz.z, 2);
                // Matches Unity 6000.0.71f1 tu.rot.yxzQuat (-0.183, 0.5, 0.683, 0.5)
                var q = t1.localRotation;
                if (q.w < 0f) q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
                Assert.Equal(-0.183f, q.x, 3);
                Assert.Equal(0.5f, q.y, 3);
                Assert.Equal(0.683f, q.z, 3);
                Assert.Equal(0.5f, q.w, 3);

                int beforeCtor = StubHits("UnityEditor.ConstrainProportionsTransformScale..ctor");
                try
                {
                    _ = new ConstrainProportionsTransformScale(Vector3.one);
                    Assert.True(StubHits("UnityEditor.ConstrainProportionsTransformScale..ctor") > beforeCtor);
                }
                finally
                {
                    Stubs.Forget("UnityEditor.ConstrainProportionsTransformScale..ctor");
                }

                Assert.Throws<NullReferenceException>(() => TransformUtils.GetInspectorRotation(null));
                Assert.Throws<NullReferenceException>(() => TransformUtils.SetInspectorRotation(null, Vector3.zero));

                Assert.False(TransformUtils.GetConstrainProportions(t1));
                Assert.True(TransformUtils.GetConstrainProportions(Array.Empty<Transform>()));
                Assert.Throws<ArgumentNullException>(() => TransformUtils.GetConstrainProportions((Transform[])null));
                Assert.False(TransformUtils.GetConstrainProportions(new Transform[] { null }));

                TransformUtils.SetConstrainProportions(t1, true);
                Assert.True(TransformUtils.GetConstrainProportions(t1));
                Assert.False(TransformUtils.GetConstrainProportions(new[] { t1, t2 }));

                TransformUtils.SetConstrainProportions(new[] { t1, t2 }, true);
                Assert.True(TransformUtils.GetConstrainProportions(new[] { t1, t2 }));
                Assert.True(Selection.DoAllGOsHaveConstrainProportionsEnabled(new Object[] { go1, go2 }));
                Assert.False(Selection.DoAllGOsHaveConstrainProportionsEnabled(new Object[] { so }));

                var ex = Assert.Throws<ArgumentNullException>(() => TransformUtils.SetConstrainProportions(new[] { t1, null }, false));
                Assert.Equal("transform", ex.ParamName);
                Assert.Throws<NullReferenceException>(() => TransformUtils.SetConstrainProportions((Transform[])null, true));
                Assert.Throws<NullReferenceException>(() => ConstrainProportionsTransformScale.SetConstrainProportions(null, true));

                // Undo.PerformUndo reverts TransformUtils.SetConstrainProportions
                TransformUtils.SetConstrainProportions(t1, false);
                Undo.IncrementCurrentGroup();
                TransformUtils.SetConstrainProportions(t1, true);
                Assert.True(TransformUtils.GetConstrainProportions(t1));
                Undo.PerformUndo();
                Assert.False(TransformUtils.GetConstrainProportions(t1));
            }
            finally
            {
                Object.DestroyImmediate(so);
                Object.DestroyImmediate(go1);
                Object.DestroyImmediate(go2);
            }
        }

        [Fact]
        public void ToolsLockedLayersOnToolChangedAndVertexDragShortcutMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            int origLocked = Tools.lockedLayers;
            int origVisible = Tools.visibleLayers;
            Tool origTool = Tools.current;
            try
            {
                Tools.lockedLayers = 1 << 3;
                Assert.Equal(1 << 3, Tools.lockedLayers);
                Tools.lockedLayers = 0;
                Assert.Equal(0, Tools.lockedLayers);

                Tools.visibleLayers = 1 << 2;
                Assert.Equal(1 << 2, Tools.visibleLayers);

                var transitions = new System.Collections.Generic.List<string>();
#pragma warning disable 618
                Tools.OnToolChangedFunc handler = (from, to) => transitions.Add($"{from}->{to}");
                Tools.onToolChanged += handler;
                try
                {
                    Tools.current = Tool.Move;
                    Tools.current = Tool.Rotate;
                    Tools.current = Tool.Scale;
                    Tools.current = Tool.Scale;
                }
                finally
                {
                    Tools.onToolChanged -= handler;
                }
#pragma warning restore 618
                Assert.Contains("Move->Rotate", transitions);
                Assert.Contains("Rotate->Scale", transitions);
                Assert.DoesNotContain("Scale->Scale", transitions);

                Tools.RepaintAllToolViews();
                Tools.UnlockHandleRectRotation();
                Assert.Throws<NullReferenceException>(() => _ = Tools.handleRect);
                Assert.Throws<NullReferenceException>(() => _ = Tools.handleRectRotation);
                Assert.Throws<NullReferenceException>(() => Tools.LockHandleRectRotation());

                var evt = Tools.vertexDraggingShortcutEvent;
                Assert.NotNull(evt);
                Assert.Equal(EventType.KeyDown, evt.type);
                Assert.Equal(KeyCode.V, evt.keyCode);
                Tools.vertexDraggingShortcutEvent = null;
                Assert.Equal(KeyCode.V, Tools.vertexDraggingShortcutEvent.keyCode);
            }
            finally
            {
                Tools.lockedLayers = origLocked;
                Tools.visibleLayers = origVisible;
                Tools.current = origTool;
            }
        }

        [Fact]
        public void EditorHelpersAndToolModeOwnerMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var assets = AssetDatabase.ListForTests("[]");
            var go = new GameObject("EdTest");
            var so = ScriptableObject.CreateInstance<HelperSO>();
            Editor edSingle = null, edMulti = null, edDerived = null, edGo = null;
            try
            {
                Assert.Equal(18f, Editor.kLineHeight);
                edSingle = Editor.CreateEditor(so, typeof(SingleEd));
                edMulti = Editor.CreateEditor(so, typeof(MultiBaseEd));
                edDerived = Editor.CreateEditor(so, typeof(MultiDerivedEd));
                edGo = Editor.CreateEditor(go);

                Assert.False(edSingle.canEditMultipleObjects);
                Assert.True(edMulti.canEditMultipleObjects);
                Assert.False(edDerived.canEditMultipleObjects);

                Assert.True(edGo.isInspectorDirty);
                edGo.isInspectorDirty = false;
                Assert.False(edGo.isInspectorDirty);

                Assert.True(edGo.IsEnabled());
                Assert.True(edGo.IsOpenForEdit());
                go.hideFlags = HideFlags.NotEditable;
                Assert.False(edGo.IsEnabled());
                Assert.True(edGo.IsOpenForEdit());
                go.hideFlags = HideFlags.None;

                Assert.False(Editor.IsAppropriateFileOpenForEdit(null));
                Assert.True(Editor.IsAppropriateFileOpenForEdit(go));
                Assert.False(edGo.HasLargeHeader());
                Assert.True(edSingle.CanOpenMultipleObjects());
                Assert.True(edSingle.ShouldTryToMakeEditableOnOpen());

                edSingle.InternalSetHidden(true);
                Assert.True(edSingle.hideInspector);
                edSingle.InternalSetContextObject(go);
                Assert.Same(go, edSingle.serializedObject.context);
                // Changing context after serializedObject is created preserves existing serializedObject.context.
                edSingle.InternalSetContextObject(so);
                Assert.Same(go, edSingle.serializedObject.context);

                Assert.False(edSingle.GetOptimizedGUIBlock(false, true, out float h));
                Assert.Equal(-1f, h);

                var capturedLogs = new System.Collections.Generic.List<(LogType type, string msg)>();
                var prevHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = new CapturingLogHandler(capturedLogs);
                try
                {
                    Assert.False(edSingle.OnOptimizedInspectorGUI(Rect.zero));
                    EditorGUIUtility.SetCurrentViewCursor(null, Vector2.zero, MouseCursor.Arrow);
                    EditorGUIUtility.ClearCurrentViewCursor();
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                }
                Assert.Contains(capturedLogs, e => e.type == LogType.Error && e.msg == "Not supported");
                Assert.Contains(capturedLogs, e => e.type == LogType.Error && e.msg == "EditorGUIUtility.SetCurrentViewCursor called outside an editor OnGUI");
                Assert.Contains(capturedLogs, e => e.type == LogType.Error && e.msg == "EditorGUIUtility.ClearCurrentViewCursor called outside an editor OnGUI");

                // Inside Editor OnGUI, SetCurrentViewCursor / ClearCurrentViewCursor emit Stubs.Ignored
                int beforeSetCur = StubHits("UnityEditor.EditorGUIUtility.SetCurrentViewCursor");
                int beforeClrCur = StubHits("UnityEditor.EditorGUIUtility.ClearCurrentViewCursor");
                GUIUtility.BeginGUI(1, 777, 0);
                try
                {
                    EditorGUIUtility.SetCurrentViewCursor(null, Vector2.zero, MouseCursor.Arrow);
                    EditorGUIUtility.ClearCurrentViewCursor();
                    Assert.True(StubHits("UnityEditor.EditorGUIUtility.SetCurrentViewCursor") > beforeSetCur);
                    Assert.True(StubHits("UnityEditor.EditorGUIUtility.ClearCurrentViewCursor") > beforeClrCur);
                }
                finally
                {
                    GUIUtility.EndGUI(0);
                    Stubs.Forget("UnityEditor.EditorGUIUtility.SetCurrentViewCursor");
                    Stubs.Forget("UnityEditor.EditorGUIUtility.ClearCurrentViewCursor");
                }

                // LoadIconForSkin shares HiDPI Stubs.Ignored with LoadIcon
                float prevPpp = GUIUtility.pixelsPerPoint;
                int beforeHiDpi = StubHits("UnityEditor.EditorGUIUtility.LoadIcon.HiDPI");
                try
                {
                    GUIUtility.pixelsPerPoint = 2f;
                    _ = EditorGUIUtility.LoadIconForSkin("MoveTool", 1);
                    Assert.True(StubHits("UnityEditor.EditorGUIUtility.LoadIcon.HiDPI") > beforeHiDpi);
                }
                finally
                {
                    GUIUtility.pixelsPerPoint = prevPpp;
                    Stubs.Forget("UnityEditor.EditorGUIUtility.LoadIcon.HiDPI");
                }

                // OnForceReloadInspector refreshes targets while m_SerializedObject is live;
                // CleanupPropertyEditor disposes m_SerializedObject so next read rebuilds with m_Context (so).
                edSingle.OnForceReloadInspector();
                Assert.Same(so, edSingle.target);
                Assert.Same(go, edSingle.serializedObject.context);
                edSingle.CleanupPropertyEditor();
                Assert.Same(so, edSingle.serializedObject.context);

                // propertyViewer syncs inspectorMode and clears cached m_SerializedObject without disposing prior reference
                var beforeViewerSo = edSingle.serializedObject;
                var viewer = new TestPropertyView { inspectorMode = InspectorMode.Debug };
                edSingle.propertyViewer = viewer;
                Assert.Same(viewer, edSingle.propertyViewer);
                Assert.Equal(InspectorMode.Debug, edSingle.inspectorMode);
                Assert.True(beforeViewerSo.isValid);
                Assert.NotSame(beforeViewerSo, edSingle.serializedObject);
                edSingle.propertyViewer = null;

                // GetWorldBoundsOfTarget on renderer-less Component returns Bounds(position, Vector3.zero)
                go.transform.position = new Vector3(10f, 2f, 3f);
                var bareBounds = edSingle.GetWorldBoundsOfTarget(go.transform);
                Assert.Equal(new Vector3(10f, 2f, 3f), bareBounds.center);
                Assert.Equal(Vector3.zero, bareBounds.size);

                var owner = (IToolModeOwner)edSingle;
                Assert.True(owner.areToolModesAvailable);
                Assert.False(owner.ModeSurvivesSelectionChange(0));
                Assert.Equal(edSingle.GetInstanceID(), owner.GetInstanceID());

                var exc = new Editor.SerializedObjectNotCreatableException("nope");
                Assert.Equal("nope", exc.Message);
            }
            finally
            {
                if (edSingle != null) Object.DestroyImmediate(edSingle);
                if (edMulti != null) Object.DestroyImmediate(edMulti);
                if (edDerived != null) Object.DestroyImmediate(edDerived);
                if (edGo != null) Object.DestroyImmediate(edGo);
                Object.DestroyImmediate(so);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void InternalEditorUtilityAndEditorUtilityHelpersMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal("0.0", InternalEditorUtility.CountToString(0));
            Assert.Equal("499.0", InternalEditorUtility.CountToString(499));
            Assert.Equal("0.5k", InternalEditorUtility.CountToString(500));
            Assert.Equal("1.5k", InternalEditorUtility.CountToString(1500));
            Assert.Equal("0.5M", InternalEditorUtility.CountToString(500000));
            Assert.Equal("2.5G", InternalEditorUtility.CountToString(2500000000));

            Assert.Equal(new Vector2(1.5f, -2.5f), InternalEditorUtility.PassAndReturnVector2(new Vector2(1.5f, -2.5f)));
            var c32 = InternalEditorUtility.PassAndReturnColor32(new Color32(1, 2, 3, 4));
            Assert.Equal((1, 2, 3, 4), (c32.r, c32.g, c32.b, c32.a));

            Assert.Equal("app", InternalEditorUtility.GetApplicationExtensionForRuntimePlatform(RuntimePlatform.OSXEditor));
            Assert.Equal("exe", InternalEditorUtility.GetApplicationExtensionForRuntimePlatform(RuntimePlatform.WindowsEditor));
            Assert.Equal("", InternalEditorUtility.GetApplicationExtensionForRuntimePlatform(RuntimePlatform.LinuxEditor));

            Assert.True(InternalEditorUtility.IsScriptOrAssembly("Foo.cs"));
            Assert.False(InternalEditorUtility.IsScriptOrAssembly("Foo.txt"));
            Assert.True(InternalEditorUtility.IsUnityAssembly(typeof(GameObject)));
            Assert.False(InternalEditorUtility.IsUnityAssembly(typeof(string)));

            Assert.True(InternalEditorUtility.GetSortingLayerCount() >= 1);
            Assert.Equal("Default", InternalEditorUtility.GetSortingLayerName(0));
            Assert.Equal("<unknown layer>", InternalEditorUtility.GetSortingLayerName(999));
            Assert.Equal(0, InternalEditorUtility.GetSortingLayerUniqueID(0));
            Assert.True(InternalEditorUtility.IsSortingLayerDefault(0));
            Assert.False(InternalEditorUtility.IsSortingLayerDefault(999));

            InternalEditorUtility.expandedProjectWindowItems = new[] { 10, 20 };
            Assert.Equal(new[] { 10, 20 }, InternalEditorUtility.expandedProjectWindowItems);
            InternalEditorUtility.expandedProjectWindowItems = null;
            Assert.Empty(InternalEditorUtility.expandedProjectWindowItems);

            Assert.Equal(DllType.Native, InternalEditorUtility.DetectDotNetDll(null));
            Assert.Equal(DllType.Unknown, InternalEditorUtility.DetectDotNetDll("/nonexistent/path/xyz.dll"));
            string managedDll = typeof(GameObject).Assembly.Location;
            Assert.Equal(DllType.ManagedNET40, InternalEditorUtility.DetectDotNetDll(managedDll));
            Assert.True(InternalEditorUtility.IsDotNetDll(managedDll));
            Assert.True(InternalEditorUtility.IsDotNet4Dll(managedDll));

            int beforeReload = StubHits("EditorUtility.RequestScriptReload");
            try
            {
#pragma warning disable 618
                InternalEditorUtility.RequestScriptReload();
#pragma warning restore 618
                Assert.True(InternalEditorUtility.IsScriptReloadRequested());
                Assert.Equal(beforeReload, StubHits("EditorUtility.RequestScriptReload"));
            }
            finally
            {
                EditorApplication.ClearScriptReloadRequest();
                Stubs.Forget("EditorUtility.RequestScriptReload");
            }

            // DetermineDepthOrder
            var r1 = new GameObject("R1");
            var r2 = new GameObject("R2");
            var c1 = new GameObject("C1");
            var c2 = new GameObject("C2");
            var gc1 = new GameObject("GC1");
            var gc2 = new GameObject("GC2");
            try
            {
                c1.transform.SetParent(r1.transform);
                c2.transform.SetParent(r1.transform);
                gc1.transform.SetParent(c1.transform);
                gc2.transform.SetParent(c2.transform);
                Assert.Equal(0, InternalEditorUtility.DetermineDepthOrder(r1.transform, r1.transform));
                Assert.Equal(-1, InternalEditorUtility.DetermineDepthOrder(r1.transform, c1.transform));
                Assert.Equal(1, InternalEditorUtility.DetermineDepthOrder(c1.transform, r1.transform));
                Assert.Equal(-1, InternalEditorUtility.DetermineDepthOrder(c1.transform, c2.transform));
                Assert.Equal(-1, InternalEditorUtility.DetermineDepthOrder(gc1.transform, gc2.transform));
                Assert.Equal(0, InternalEditorUtility.DetermineDepthOrder(gc1.transform, c2.transform));
                Assert.Equal(0, InternalEditorUtility.DetermineDepthOrder(r1.transform, r2.transform));

                // CollectDeepHierarchy
                var collected = EditorUtility.CollectDeepHierarchy(new Object[] { r1 });
                Assert.Contains(r1, collected);
                Assert.Contains(c1, collected);
                Assert.Contains(gc1, collected);
                Assert.Contains(gc2.transform, collected);
                Assert.Empty(EditorUtility.CollectDeepHierarchy(null));

                // IsValidUnityYAML
                Assert.False(EditorUtility.IsValidUnityYAML(null));
                Assert.False(EditorUtility.IsValidUnityYAML(""));
                Assert.True(EditorUtility.IsValidUnityYAML("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: A\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a:\n\tb: 1\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: \"hello\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: }\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: \"{\"\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: # {\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: {name: Player's, x: 1}\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: \"hello\nb: {x: 1\n"));
                Assert.True(EditorUtility.IsValidUnityYAML("a: \"\\\"{\"\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("a: \"hello\\\n\"\nb: {unclosed\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("a: \"hello\\\r\n\"\nb: {unclosed\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("m_Name: Player's\nm_Bad: {unclosed\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("%YAML 1.1\n--- !u!1 &1\n  : : : [unclosed\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("a: {x: 1\n"));
                Assert.False(EditorUtility.IsValidUnityYAML("a: {]\n"));

                // Camera / Renderer / WarnPrefab
                Assert.Throws<ArgumentNullException>(() => EditorUtility.SetCameraAnimateMaterials(null, true));
                Assert.Throws<ArgumentNullException>(() => EditorUtility.SetCameraAnimateMaterialsTime(null, 1f));
                EditorUtility.SetSelectedRenderState(null, EditorSelectedRenderState.Hidden);
                Assert.True(EditorUtility.WarnPrefab(r1, "T", "W", "OK"));
            }
            finally
            {
                Object.DestroyImmediate(r1);
                Object.DestroyImmediate(r2);
            }
        }

        [Fact]
        public void DefaultWebScreenAndSortingLayerLockedReadProjectSettings()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            string tmpDir = Path.Combine(Path.GetTempPath(), "unbound_webscreen_test_" + Guid.NewGuid().ToString("N"));
            string prevProject = ProjectInfo.ProjectPath;
            bool prevPlaying = EditorApplication.isPlaying;
            var savedLayers = SortingLayer.s_Layers.ToArray();
            try
            {
                Directory.CreateDirectory(Path.Combine(tmpDir, "ProjectSettings"));
                File.WriteAllText(
                    Path.Combine(tmpDir, "ProjectSettings", "ProjectSettings.asset"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  defaultScreenWidthWeb: 1280\n  defaultScreenHeightWeb: 720\n");
                File.WriteAllText(
                    Path.Combine(tmpDir, "ProjectSettings", "TagManager.asset"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  tags: []\n  layers: []\n  m_SortingLayers:\n  - name: Default\n    uniqueID: 0\n    locked: 0\n  - name: LockedLayer\n    uniqueID: 1001\n    locked: 1\n");
                ProjectInfo.ProjectPath = tmpDir;
                SettingsAssets.Reset();

                Assert.Equal(1280f, InternalEditorUtility.defaultWebScreenWidth);
                Assert.Equal(720f, InternalEditorUtility.defaultWebScreenHeight);

                var tagFile = SettingsAssets.AtPath("ProjectSettings/TagManager.asset");
                Assert.NotNull(tagFile);
                SettingsAssets.Applied(tagFile);
                Assert.False(InternalEditorUtility.GetSortingLayerLocked(0));
                Assert.True(InternalEditorUtility.GetSortingLayerLocked(1));
                Assert.False(InternalEditorUtility.GetSortingLayerLocked(99));
                Assert.False(InternalEditorUtility.GetSortingLayerLocked(-1));

                // Verify Host GameConfig JSON contract preserves locked flag.
                var hostCfg = System.Text.Json.JsonSerializer.Deserialize<Unbound.Host.GameConfig>(
                    "{\"sortingLayers\":[{\"name\":\"Default\",\"id\":0,\"locked\":false},{\"name\":\"LockedLayer\",\"id\":1001,\"locked\":true}]}",
                    new System.Text.Json.JsonSerializerOptions { PropertyNamingPolicy = System.Text.Json.JsonNamingPolicy.CamelCase });
                Assert.NotNull(hostCfg);
                Assert.Equal(2, hostCfg!.SortingLayers.Count);
                Assert.False(hostCfg.SortingLayers[0].Locked);
                Assert.True(hostCfg.SortingLayers[1].Locked);

                // Verify PlayTagManagerState snapshots and restores locked state on Play exit.
                EditorApplication.isPlaying = true;
                Assert.True(SettingsAssets.RecordPlayTagManagerEdit(tagFile));
                SortingLayer.s_Layers.Clear();
                SortingLayer.AddProjectLayer("Default", 0, locked: false);
                Assert.False(InternalEditorUtility.GetSortingLayerLocked(1));
                SettingsAssets.RestorePlayTagManager();
                Assert.True(InternalEditorUtility.GetSortingLayerLocked(1));
            }
            finally
            {
                EditorApplication.isPlaying = prevPlaying;
                ProjectInfo.ProjectPath = prevProject;
                SettingsAssets.Reset();
                SortingLayer.s_Layers.Clear();
                SortingLayer.s_Layers.AddRange(savedLayers);
                try { Directory.Delete(tmpDir, true); } catch { }
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly System.Collections.Generic.List<(LogType type, string msg)> m_Logs;
            public CapturingLogHandler(System.Collections.Generic.List<(LogType type, string msg)> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                m_Logs.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                m_Logs.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplemented()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            try
            {
                int beforeTpl = StubHits("UnityEditor.AssetsMenuUtility.GetScriptTemplatePath");
                Assert.Null(AssetsMenuUtility.GetScriptTemplatePath(ScriptTemplate.CSharp_NewBehaviourScript));
                Assert.True(StubHits("UnityEditor.AssetsMenuUtility.GetScriptTemplatePath") > beforeTpl);

                int beforeRot = StubHits("UnityEditor.TransformUtils.GetInspectorRotation");
                Assert.Equal(default, TransformUtils.GetInspectorRotation(null));
                Assert.True(StubHits("UnityEditor.TransformUtils.GetInspectorRotation") > beforeRot);

                int beforeLocked = StubHits("UnityEditor.Tools.lockedLayers");
                Assert.Equal(0, Tools.lockedLayers);
                Assert.True(StubHits("UnityEditor.Tools.lockedLayers") > beforeLocked);

                int beforeCount = StubHits("UnityEditorInternal.InternalEditorUtility.CountToString");
                Assert.Null(InternalEditorUtility.CountToString(10));
                Assert.True(StubHits("UnityEditorInternal.InternalEditorUtility.CountToString") > beforeCount);

                int beforeYaml = StubHits("UnityEditor.EditorUtility.IsValidUnityYAML");
                Assert.False(EditorUtility.IsValidUnityYAML("a: 1"));
                Assert.True(StubHits("UnityEditor.EditorUtility.IsValidUnityYAML") > beforeYaml);
            }
            finally
            {
                Stubs.Forget("UnityEditor.AssetsMenuUtility.GetScriptTemplatePath");
                Stubs.Forget("UnityEditor.TransformUtils.GetInspectorRotation");
                Stubs.Forget("UnityEditor.Tools.lockedLayers");
                Stubs.Forget("UnityEditorInternal.InternalEditorUtility.CountToString");
                Stubs.Forget("UnityEditor.EditorUtility.IsValidUnityYAML");
            }
        }
    }
}
