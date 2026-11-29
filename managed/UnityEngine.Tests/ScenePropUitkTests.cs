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

        [Fact]
        public void EditorSceneManagerReordersAndCountsLoadedScenes()
        {
            var prev = new List<Unbound.Runtime.SceneData>(Unbound.Runtime.SceneRegistry.Loaded);
            var prevActive = Unbound.Runtime.SceneRegistry.Active;
            var a = Unbound.Runtime.SceneRegistry.Create("A", "Assets/A.unity", -1);
            a.IsLoaded = true;
            var b = Unbound.Runtime.SceneRegistry.Create("B", "Assets/B.unity", -1);
            b.IsLoaded = true;
            var c = Unbound.Runtime.SceneRegistry.Create("C", "Assets/C.unity", -1);
            c.IsLoaded = false;
            try
            {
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
            }
            finally
            {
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

                // Fallback to defaultValue when context has no matching key or no context is set.
                holder.goRef.defaultValue = def;
                holder.goRef.exposedName = new PropertyName("missing-key");
                so.Update();
                Assert.Same(def, prop.exposedReferenceValue);

                var noCtx = new SerializedObject(holder);
                var noCtxProp = noCtx.FindProperty("goRef");
                Assert.Same(def, noCtxProp.exposedReferenceValue);
                noCtxProp.exposedReferenceValue = t1;
                noCtx.ApplyModifiedPropertiesWithoutUndo();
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

            // Null/empty paths and absent removals are no-ops.
            child.AddStyleSheetPath(null);
            child.AddStyleSheetPath("");
            Assert.False(child.HasStyleSheetPath(null));
            Assert.False(child.HasStyleSheetPath(""));
            Assert.False(child.HasStyleSheetPath("NoSuchSheet"));
            child.RemoveStyleSheetPath("NoSuchSheet");

            var defItem = new DropdownOptionListItem();
            Assert.Equal(2, defItem.childCount);
            Assert.IsType<TextField>(defItem[0]);
            Assert.IsType<ObjectField>(defItem[1]);
            Assert.Equal("", ((TextField)defItem[0]).bindingPath);
            Assert.Equal("", ((ObjectField)defItem[1]).bindingPath);

            var bound = new DropdownOptionListItem("m_Text", "m_Image");
            Assert.Equal("m_Text", ((TextField)bound[0]).bindingPath);
            Assert.Equal("m_Image", ((ObjectField)bound[1]).bindingPath);

            var data = new DropdownOptionListItem.UxmlSerializedData();
            Assert.IsType<DropdownOptionListItem>(data.CreateInstance());
        }
    }
}
