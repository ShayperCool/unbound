using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.UIElements;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class ScenePropUitkTests
    {
        sealed class Holder : ScriptableObject
        {
            public ExposedReference<GameObject> goRef;
            public int plainInt = 3;
        }

        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void EditorSceneManagerReordersAndCountsLoadedScenes()
        {
            var prev = new List<Unbound.Runtime.SceneData>(Unbound.Runtime.SceneRegistry.Loaded);
            var prevActive = Unbound.Runtime.SceneRegistry.Active;
            bool prevPlaying = Unbound.Runtime.EditorSession.IsPlaying;
            var a = Unbound.Runtime.SceneRegistry.Create("A", "Assets/A.unity", -1);
            a.IsLoaded = true;
            var b = Unbound.Runtime.SceneRegistry.Create("B", "Assets/B.unity", -1);
            b.IsLoaded = true;
            var c = Unbound.Runtime.SceneRegistry.Create("C", "Assets/C.unity", -1);
            c.IsLoaded = false;
            try
            {
                Unbound.Runtime.EditorSession.IsPlaying = false;
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(new[] { a, b, c });
                Unbound.Runtime.SceneRegistry.Active = b;

                #pragma warning disable 618
                Assert.Equal(2, EditorSceneManager.loadedSceneCount);
                #pragma warning restore 618
                Assert.Equal(3, SceneManager.sceneCount);

                EditorSceneManager.MoveSceneBefore(new Scene(c.Handle), new Scene(a.Handle));
                Assert.Equal(new[] { c, a, b }, Unbound.Runtime.SceneRegistry.Loaded);
                Assert.Same(b, Unbound.Runtime.SceneRegistry.Active);

                EditorSceneManager.MoveSceneAfter(new Scene(c.Handle), new Scene(b.Handle));
                Assert.Equal(new[] { a, b, c }, Unbound.Runtime.SceneRegistry.Loaded);

                // Same scene and invalid scenes are no-ops.
                EditorSceneManager.MoveSceneBefore(new Scene(a.Handle), new Scene(a.Handle));
                EditorSceneManager.MoveSceneBefore(default, new Scene(a.Handle));
                EditorSceneManager.MoveSceneAfter(new Scene(a.Handle), default);
                Assert.Equal(new[] { a, b, c }, Unbound.Runtime.SceneRegistry.Loaded);

                // Unloaded scene at index 0: MarkSceneDirty returns false; MarkAllScenesDirty skips it; CloseScene refuses closing the last loaded scene.
                EditorSceneManager.MoveSceneBefore(new Scene(c.Handle), new Scene(a.Handle));
                Assert.False(EditorSceneManager.MarkSceneDirty(new Scene(c.Handle)));
                Assert.False(c.IsDirty);
                EditorSceneManager.MarkAllScenesDirty();
                Assert.False(c.IsDirty);
                Assert.True(a.IsDirty);
                Assert.True(b.IsDirty);

                // SceneAssetExists rejects non-.unity paths, folders, and existing relative files in host CWD outside ProjectPath.
                Assert.False(SceneManagerInternal.SceneAssetExists("Assets"));
                Assert.False(SceneManagerInternal.SceneAssetExists("Assets/Resources/ProbeStyles.uss"));
                Assert.False(SceneManagerInternal.SceneAssetExists("NonExistent/DoesNotExist.unity"));
                var cwdRelFile = $"unbound_scene_exists_test_{Guid.NewGuid():N}.unity";
                var cwdFullFile = System.IO.Path.Combine(System.IO.Directory.GetCurrentDirectory(), cwdRelFile);
                var prevProjectPath = UnityEngine.ProjectInfo.ProjectPath;
                var fakeProjectDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"unbound_proj_{Guid.NewGuid():N}");
                System.IO.Directory.CreateDirectory(fakeProjectDir);
                System.IO.File.WriteAllText(cwdFullFile, "");
                try
                {
                    UnityEngine.ProjectInfo.ProjectPath = fakeProjectDir;
                    Assert.False(SceneManagerInternal.SceneAssetExists(cwdRelFile));
                }
                finally
                {
                    UnityEngine.ProjectInfo.ProjectPath = prevProjectPath;
                    if (System.IO.File.Exists(cwdFullFile)) System.IO.File.Delete(cwdFullFile);
                    if (System.IO.Directory.Exists(fakeProjectDir)) System.IO.Directory.Delete(fakeProjectDir, true);
                }

                Assert.True(EditorSceneManager.CloseScene(new Scene(b.Handle), true));
                Assert.Same(a, Unbound.Runtime.SceneRegistry.Active);
                Assert.False(EditorSceneManager.CloseScene(new Scene(a.Handle), true));
                Assert.Same(a, Unbound.Runtime.SceneRegistry.Active);
                Assert.True(a.IsLoaded);

                // ClearLoadedForSetup in Edit mode preserves DontSaveInEditor roots, fires sceneClosed, and does not fire sceneUnloaded.
                var keepRoot = new GameObject("DontSaveRoot") { hideFlags = HideFlags.DontSaveInEditor };
                SceneManager.MoveGameObjectToScene(keepRoot, new Scene(a.Handle));
                int closedCount = 0;
                int unloadedCount = 0;
                EditorSceneManager.SceneClosedCallback onClosed = _ => closedCount++;
                UnityEngine.Events.UnityAction<Scene> onUnloaded = _ => unloadedCount++;
                EditorSceneManager.sceneClosed += onClosed;
                SceneManager.sceneUnloaded += onUnloaded;
                try
                {
                    SceneManagerInternal.ClearLoadedForSetup();
                    Assert.Equal(1, closedCount);
                    Assert.Equal(0, unloadedCount);
                    Assert.True(keepRoot != null);
                }
                finally
                {
                    EditorSceneManager.sceneClosed -= onClosed;
                    SceneManager.sceneUnloaded -= onUnloaded;
                    if (keepRoot != null) Object.DestroyImmediate(keepRoot);
                }
            }
            finally
            {
                Unbound.Runtime.EditorSession.IsPlaying = prevPlaying;
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(prev);
                Unbound.Runtime.SceneRegistry.Active = prevActive;
                Unbound.Runtime.SceneRegistry.Forget(a);
                Unbound.Runtime.SceneRegistry.Forget(b);
                Unbound.Runtime.SceneRegistry.Forget(c);
            }
        }

        [Fact]
        public void SerializedPropertyExposedReferenceResolvesUpdatesAndFallsBack()
        {
            var dirGo = new GameObject("Dir");
            var director = dirGo.AddComponent<PlayableDirector>();
            var t1 = new GameObject("T1");
            var t2 = new GameObject("T2");
            var def = new GameObject("Def");
            var holder = ScriptableObject.CreateInstance<Holder>();
            try
            {
                var so = new SerializedObject(holder, director);
                var prop = so.FindProperty("goRef");
                Assert.Equal(SerializedPropertyType.ExposedReference, prop.propertyType);
                Assert.Null(prop.exposedReferenceValue);

                prop.exposedReferenceValue = t1;
                so.ApplyModifiedPropertiesWithoutUndo();
                so.Update();
                string name1 = prop.FindPropertyRelative("exposedName").stringValue;
                Assert.False(string.IsNullOrEmpty(name1));
                Assert.Same(t1, prop.exposedReferenceValue);
                Assert.Same(t1, director.GetReferenceValue(new PropertyName(name1), out bool valid1));
                Assert.True(valid1);

                prop.exposedReferenceValue = t2;
                so.ApplyModifiedPropertiesWithoutUndo();
                so.Update();
                Assert.Equal(name1, prop.FindPropertyRelative("exposedName").stringValue);
                Assert.Same(t2, prop.exposedReferenceValue);

                prop.exposedReferenceValue = null;
                so.ApplyModifiedPropertiesWithoutUndo();
                so.Update();
                Assert.Null(prop.exposedReferenceValue);
                Assert.Null(director.GetReferenceValue(new PropertyName(name1), out bool validNull));
                Assert.True(validNull);

                // boxedValue on ExposedReference<T> and PropertyName
                prop.boxedValue = t1;
                so.ApplyModifiedPropertiesWithoutUndo();
                so.Update();
                Assert.Same(t1, prop.boxedValue);
                prop.boxedValue = null;
                so.ApplyModifiedPropertiesWithoutUndo();
                so.Update();
                Assert.Null(prop.boxedValue);
                Assert.Throws<InvalidCastException>(() => prop.boxedValue = "not-an-object");

                var nameProp = prop.FindPropertyRelative("exposedName");
                Assert.IsType<string>(nameProp.boxedValue);
                nameProp.boxedValue = "boxed-key";
                Assert.Equal("boxed-key", nameProp.stringValue);
                nameProp.boxedValue = null;
                Assert.Equal("", nameProp.stringValue);
                Assert.Throws<InvalidCastException>(() => nameProp.boxedValue = 123);

                // Fallback to defaultValue when context has no matching key or no context is set.
                holder.goRef.defaultValue = def;
                holder.goRef.exposedName = new PropertyName("missing-key");
                so.Update();
                Assert.Same(def, prop.exposedReferenceValue);

                var noCtx = new SerializedObject(holder);
                var noCtxProp = noCtx.FindProperty("goRef");
                Assert.Same(def, noCtxProp.exposedReferenceValue);
                noCtxProp.exposedReferenceValue = t1;
                // Unity applies immediately in the no-context branch without requiring ApplyModifiedProperties().
                Assert.Same(t1, holder.goRef.defaultValue);
                Assert.False(noCtx.hasModifiedProperties);
                noCtx.Update();
                Assert.Same(t1, noCtxProp.exposedReferenceValue);

                var intProp = so.FindProperty("plainInt");
                Assert.Null(intProp.exposedReferenceValue);
                Assert.Throws<InvalidOperationException>(() => intProp.exposedReferenceValue = t1);
            }
            finally
            {
                Object.DestroyImmediate(holder);
                Object.DestroyImmediate(def);
                Object.DestroyImmediate(t2);
                Object.DestroyImmediate(t1);
                Object.DestroyImmediate(dirGo);
            }
        }

        [Fact]
        public void VisualElementHelpersAndDropdownOptionListItemMatchContract()
        {
            var root = new VisualElement { name = "R" };
            var sv = new ScrollView { name = "SV" };
            var child = new VisualElement { name = "C" };
            root.Add(sv);
            sv.Add(child);
            Assert.Same(root, root.GetRoot());
            Assert.Same(root, child.GetRoot());

            child.SetSize(new Vector2(88f, 33f));
            Assert.Equal(88f, child.style.width.value.value);
            Assert.Equal(33f, child.style.height.value.value);
            Assert.Equal(88f, child.layout.width);
            Assert.Equal(33f, child.layout.height);
            // Repeated SetSize with unchanged layout does not clobber an explicit inline style change.
            child.style.width = 200f;
            child.SetSize(new Vector2(88f, 33f));
            Assert.Equal(200f, child.style.width.value.value);

            // GetRoot returns panel.visualTree when attached, including during DetachFromPanelEvent.
            using var panel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault());
            panel.visualTree.Add(root);
            Assert.Same(panel.visualTree, child.GetRoot());
            VisualElement rootDuringDetach = null;
            child.RegisterCallback<DetachFromPanelEvent>(_ => rootDuringDetach = child.GetRoot());
            child.RemoveFromHierarchy();
            Assert.Same(panel.visualTree, rootDuringDetach);

            // Missing paths log Unity's warning; AddStyleSheetPath suppresses instanceId:<digits>.
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                Assert.Throws<ArgumentNullException>(() => child.AddStyleSheetPath(null));
                child.AddStyleSheetPath("");
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message == "Style sheet not found for path \"\"");
                capture.Entries.Clear();
                child.AddStyleSheetPath("instanceId:-42");
                Assert.Empty(capture.Entries);
                Assert.False(child.HasStyleSheetPath(""));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message == "Style sheet not found for path \"\"");
                capture.Entries.Clear();
                child.RemoveStyleSheetPath("");
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message == "Style sheet not found for path \"\"");
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }

            var defItem = new DropdownOptionListItem();
            Assert.Equal(2, defItem.childCount);
            Assert.IsType<TextField>(defItem[0]);
            Assert.IsType<ObjectField>(defItem[1]);
            Assert.Equal("", ((TextField)defItem[0]).bindingPath);
            Assert.Equal("", ((ObjectField)defItem[1]).bindingPath);
            Assert.Equal(typeof(Sprite), ((ObjectField)defItem[1]).objectType);

            // Binding a BindableElement to an ExposedReference<T> property logs no warning (matches Unity SerializedObjectBindingContext).
            var bindDirGo = new GameObject("BindDir");
            var bindDir = bindDirGo.AddComponent<PlayableDirector>();
            var bindHolder = ScriptableObject.CreateInstance<Holder>();
            var bindCapture = new CaptureLogHandler();
            var prevBindHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = bindCapture;
            Unbound.Runtime.Stubs.Forget("UnityEditor.UIElements.BindingExtensions.BindProperty (ExposedReference)");
            try
            {
                using var bindPanel = new Panel(null, ContextType.Editor, EventDispatcher.CreateDefault());
                var rootEl = new VisualElement();
                var targetEl = new BindableElement { bindingPath = "goRef" };
                rootEl.Add(targetEl);
                bindPanel.visualTree.Add(rootEl);
                rootEl.Bind(new SerializedObject(bindHolder, bindDir));
                Assert.Empty(bindCapture.Entries);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevBindHandler;
                Object.DestroyImmediate(bindHolder);
                Object.DestroyImmediate(bindDirGo);
            }

            var bound = new DropdownOptionListItem("m_Text", "m_Image");
            Assert.Equal("m_Text", ((TextField)bound[0]).bindingPath);
            Assert.Equal("m_Image", ((ObjectField)bound[1]).bindingPath);

            var data = new DropdownOptionListItem.UxmlSerializedData();
            Assert.IsType<DropdownOptionListItem>(data.CreateInstance());
        }
    }
}
