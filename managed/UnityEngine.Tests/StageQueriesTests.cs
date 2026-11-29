using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// The stage and scene queries editor code and packages ask, as the Unity 6000.0.71f1 Editor
    /// answers them outside Prefab mode (tests/projects/scenesave prefab-api): the main stage for
    /// every scene object, the default scene culling mask, no preview scenes; a SerializedObject's
    /// native pointer until it is disposed; Undo.postprocessModifications on a recorded apply.
    /// </summary>
    [Collection("Frames")]
    public class StageQueriesTests
    {
        [Fact]
        public void TheMainStageHoldsEverySceneObject()
        {
            var go = new GameObject("staged");
            try
            {
                var scene = go.scene;
                Assert.Equal(SceneCullingMasks.DefaultSceneCullingMask, EditorSceneManager.GetSceneCullingMask(scene));
                Assert.Equal(16140901064495857664UL, SceneCullingMasks.DefaultSceneCullingMask);
                Assert.Equal(0UL, EditorSceneManager.GetSceneCullingMask(default));
                Assert.False(EditorSceneManager.IsPreviewScene(scene));
                Assert.False(EditorSceneManager.IsPreviewSceneObject(go));
                Assert.Null(PrefabStageUtility.GetCurrentPrefabStage());
                var main = StageUtility.GetMainStage();
                Assert.Same(main, StageUtility.GetCurrentStage());
                Assert.Same(main, StageUtility.GetStage(go));
                Assert.Same(main, StageUtility.GetStage(scene));
                Assert.Same(main, StageUtility.GetStage(default(Scene)));
                Assert.Equal(SceneCullingMasks.MainStageSceneViewObjects, main.GetCombinedSceneCullingMaskForCamera());
                // A root of a loaded scene stays where it is; a child stays a child; none is ignored.
                StageUtility.PlaceGameObjectInCurrentStage(go);
                Assert.Equal(scene, go.scene);
                var child = new GameObject("child");
                child.transform.SetParent(go.transform, false);
                StageUtility.PlaceGameObjectInCurrentStage(child);
                Assert.Same(go.transform, child.transform.parent);
                StageUtility.PlaceGameObjectInCurrentStage(null);
                Assert.Contains(go.GetComponent<Transform>(), main.FindComponentsOfType<Transform>());
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void APlainGameObjectIsItsOwnPrefabRoot()
        {
            var root = new GameObject("root");
            var child = new GameObject("child");
            child.transform.SetParent(root.transform, false);
            try
            {
#pragma warning disable CS0618
                // Not of an instance: the object itself (measured for a plain child).
                Assert.Same(root, PrefabUtility.FindPrefabRoot(root));
                Assert.Same(child, PrefabUtility.FindPrefabRoot(child));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.FindPrefabRoot(null));
#pragma warning restore CS0618
                Assert.Null(PrefabUtility.GetPropertyModifications(child));
                Assert.Equal("Provided GameObject is not a Prefab instance", Assert.Throws<ArgumentException>(() => PrefabUtility.GetObjectOverrides(root, true)).Message);
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.GetObjectOverrides(null));
                Assert.Throws<ArgumentNullException>(() => PrefabUtility.FindAllInstancesOfPrefab(null));
                Assert.Equal("FindAllInstancesOfPrefab must be called with a Prefab asset.", Assert.Throws<ArgumentException>(() => PrefabUtility.FindAllInstancesOfPrefab(root)).Message);
            }
            finally { Object.DestroyImmediate(root); }
        }

        [Fact]
        public void ASerializedObjectHasANativePointerUntilDisposed()
        {
            var go = new GameObject("pointer");
            try
            {
                var field = typeof(SerializedObject).GetField("m_NativeObjectPtr", BindingFlags.Instance | BindingFlags.NonPublic);
                var serialized = new SerializedObject(go.transform);
                Assert.NotEqual(IntPtr.Zero, (IntPtr)field.GetValue(serialized));
                serialized.Dispose();
                Assert.Equal(IntPtr.Zero, (IntPtr)field.GetValue(serialized));
            }
            finally { Object.DestroyImmediate(go); }
        }

        sealed class Messages : ILogHandler
        {
            internal readonly List<string> Values = new List<string>();
            public void LogFormat(LogType type, Object context, string format, params object[] args) => Values.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => Values.Add(exception.Message);
        }

        [Fact]
        public void PostprocessHandlersRunAtTheFlushChainedAndAThrowingOneIsLogged()
        {
            var go = new GameObject("chained");
            var previous = Debug.unityLogger.logHandler;
            var messages = new Messages();
            var order = new List<string>();
            Undo.FlushUndoRecordObjects();
            Undo.PostprocessModifications first = m => { order.Add("first " + m.Length); return Array.Empty<UndoPropertyModification>(); };
            Undo.PostprocessModifications second = m => { order.Add("second " + m.Length); throw new InvalidOperationException("handler failed"); };
            Undo.postprocessModifications += first;
            Undo.postprocessModifications += second;
            try
            {
                Debug.unityLogger.logHandler = messages;
                var serialized = new SerializedObject(go.transform);
                serialized.FindProperty("m_LocalPosition.z").floatValue = 4f;
                Assert.True(serialized.ApplyModifiedProperties());
                // Applied at once; the handlers run when Undo's records are flushed.
                Assert.Equal(4f, go.transform.localPosition.z);
                Assert.Empty(order);
                Undo.FlushUndoRecordObjects();
                Assert.Equal(new[] { "first 1", "second 0" }, order);
                Assert.Contains("handler failed", messages.Values);
                Assert.Equal(4f, go.transform.localPosition.z);
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
                Undo.postprocessModifications -= first;
                Undo.postprocessModifications -= second;
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void ModificationsAreOrderedByTargetKeepingEachTargetsOrder()
        {
            var data = new PrefabInstanceData { SourceGuid = "g" };
            data.Stored.Add((new ObjectRef(30, "g", 3), "m_Name", "x", default));
            data.Stored.Add((new ObjectRef(10, "g", 3), "m_LocalPosition.x", "0", default));
            data.Stored.Add((new ObjectRef(10, "g", 3), "m_LocalRotation.w", "1", default));
            data.Stored.Add((new ObjectRef(20, "g", 3), "count", "5", default));
            data.Stored.Add((new ObjectRef(10, "g", 3), "m_LocalEulerAnglesHint.x", "0", default));
            // Signed file ids: a model's objects have negative ones, ordered before.
            data.Stored.Add((new ObjectRef(-8679921383154817045, "g", 3), "m_Materials.Array.size", "1", default));
            data.OrderByTarget();
            Assert.Equal(new[] { "m_Materials.Array.size", "m_LocalPosition.x", "m_LocalRotation.w", "m_LocalEulerAnglesHint.x", "count", "m_Name" },
                data.Stored.ConvertAll(m => m.Path));
        }

        [Fact]
        public void AnInstancesDefaultOverridesHaveTheRootsPoseAndName()
        {
            var root = new GameObject("Root");
            root.transform.localPosition = new Vector3(1f, 0.5f, -2f);
            root.transform.localRotation = new Quaternion(0f, 0.70710677f, 0f, 0.70710677f);
            var ui = new GameObject("Panel", typeof(RectTransform));
            ((RectTransform)ui.transform).sizeDelta = new Vector2(30f, 40f);
            try
            {
                var paths = new List<string>();
                var values = new List<string>();
                foreach (var (target, path) in PrefabUtility.DefaultOverrides(root))
                {
                    paths.Add(path);
                    values.Add(PrefabUtility.DefaultOverrideValue(target, path));
                }
                Assert.Equal(new[] { "m_LocalPosition.x", "m_LocalPosition.y", "m_LocalPosition.z", "m_LocalRotation.w", "m_LocalRotation.x", "m_LocalRotation.y", "m_LocalRotation.z", "m_LocalEulerAnglesHint.x", "m_LocalEulerAnglesHint.y", "m_LocalEulerAnglesHint.z", "m_Name" }, paths);
                var q = root.transform.localRotation;
                Assert.Equal(new[] { "1", "0.5", "-2", FloatText.Format(q.w), "0", FloatText.Format(q.y), "0", "0", "0", "0", "Root" }, values);
                var uiPaths = new List<string>();
                foreach (var (target, path) in PrefabUtility.DefaultOverrides(ui)) uiPaths.Add(path + "=" + PrefabUtility.DefaultOverrideValue(target, path));
                Assert.Contains("m_SizeDelta.x=30", uiPaths);
                Assert.Equal("m_Name=Panel", uiPaths[^1]);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(ui);
            }
        }

        [Fact]
        public void ARecordedApplyPassesItsChangesToPostprocessModifications()
        {
            var go = new GameObject("moved");
            var seen = new List<string>();
            Undo.PostprocessModifications handler = modifications =>
            {
                foreach (var m in modifications) seen.Add($"{m.currentValue.target.name}|{m.currentValue.propertyPath}|{m.currentValue.value}|{m.previousValue.value}");
                return modifications;
            };
            Undo.FlushUndoRecordObjects();
            Undo.postprocessModifications += handler;
            try
            {
                var serialized = new SerializedObject(go.transform);
                serialized.FindProperty("m_LocalPosition.x").floatValue = 9f;
                Assert.True(serialized.ApplyModifiedProperties());
                Undo.FlushUndoRecordObjects();
                Assert.Equal(new[] { "moved|m_LocalPosition.x|9|0" }, seen);
                Assert.Equal(9f, go.transform.localPosition.x);
                // Without Undo nothing is recorded.
                seen.Clear();
                serialized.FindProperty("m_LocalPosition.y").floatValue = 2f;
                Assert.True(serialized.ApplyModifiedPropertiesWithoutUndo());
                Undo.FlushUndoRecordObjects();
                Assert.Empty(seen);
            }
            finally
            {
                Undo.postprocessModifications -= handler;
                Object.DestroyImmediate(go);
            }
        }
    }
}
