using System;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class EditorTargetlessDefaultsTests
    {
        [Fact]
        public void TargetlessEditorsMatchUnityDefaultTargetTargetsAndSerializedObject()
        {
            var types = new[]
            {
                typeof(Editor),
                typeof(GameObjectInspector),
                typeof(GenericInspector),
                typeof(MaterialEditor),
                typeof(TransformInspector),
                typeof(ScriptedImporterEditor),
            };

            foreach (var type in types)
            {
                var editor = (Editor)ScriptableObject.CreateInstance(type);
                try
                {
                    Assert.Null(editor.targets);
                    Assert.Throws<NullReferenceException>(() => _ = editor.target);
                    Assert.Throws<InvalidOperationException>(() => editor.target = null);

                    var so = editor.serializedObject;
                    Assert.NotNull(so);
                    Assert.Null(so.targetObject);
                    Assert.Empty(so.targetObjects);
                    Assert.Null(so.context);
                    Assert.False(so.forceChildVisibility);
                    Assert.False(so.hasModifiedProperties);
                    Assert.False(so.isEditingMultipleObjects);
                    Assert.Equal(64, so.maxArraySizeForMultiEditing);
                    Assert.False(so.isValid);
                    // Subsequent update on an empty SerializedObject stays safe and empty.
                    so.Update();
                    Assert.Null(so.targetObject);
                    Assert.Empty(so.targetObjects);
                }
                finally
                {
                    Object.DestroyImmediate(editor);
                }
            }
        }

        [Fact]
        public void TargetlessMaterialEditorIsVisibleAndTextureImporterInspectorSerializedObjectThrowNre()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var matEditor = ScriptableObject.CreateInstance<MaterialEditor>();
            var texInspector = (TextureImporterInspector)ScriptableObject.CreateInstance(typeof(TextureImporterInspector));
            try
            {
                Assert.Throws<NullReferenceException>(() => _ = matEditor.isVisible);

                Assert.Null(texInspector.targets);
                Assert.Throws<NullReferenceException>(() => _ = texInspector.target);
                Assert.Throws<NullReferenceException>(() => _ = texInspector.serializedObject);
                // Exception in PostSerializedObjectCreation leaves m_SerializedObject unset so repeat access still throws.
                Assert.Throws<NullReferenceException>(() => _ = texInspector.serializedObject);
            }
            finally
            {
                Object.DestroyImmediate(matEditor);
                Object.DestroyImmediate(texInspector);
            }
        }

        [Fact]
        public void CreateEditorAndInitializeProvideLiveTargetsAndDefaultMaxArraySize64()
        {
            var go = new GameObject("TargetControl");
            Editor editor = null;
            try
            {
                editor = Editor.CreateEditor(go);
                Assert.NotNull(editor);
                Assert.Same(go, editor.target);
                Assert.Single(editor.targets, go);
                var so = editor.serializedObject;
                Assert.NotNull(so);
                Assert.True(so.isValid);
                Assert.Same(go, so.targetObject);
                Assert.Equal(64, so.maxArraySizeForMultiEditing);

                // Divergent control: Initialize(null) resets back to targetless state.
                editor.Initialize(null);
                Assert.Null(editor.targets);
                Assert.Throws<NullReferenceException>(() => _ = editor.target);
                var emptySo = editor.serializedObject;
                Assert.NotNull(emptySo);
                Assert.False(emptySo.isValid);
                Assert.Null(emptySo.targetObject);
                Assert.Empty(emptySo.targetObjects);
            }
            finally
            {
                if (editor != null) Object.DestroyImmediate(editor);
                Object.DestroyImmediate(go);
            }
        }
    }
}
