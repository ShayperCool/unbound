using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    public class RecordsActivation : MonoBehaviour
    {
        public static readonly List<string> Log = new List<string>();
        public static Action<RecordsActivation, string> Hook;
        void Awake() { Log.Add("Awake " + name); Hook?.Invoke(this, "Awake"); }
        void OnEnable() { Log.Add("OnEnable " + name); Hook?.Invoke(this, "OnEnable"); }
        void OnDisable() { Log.Add("OnDisable " + name); Hook?.Invoke(this, "OnDisable"); }
    }

    public class LazySample : ScriptableObject
    {
        public LazyLoadReference<Texture2D> mat;
        public LazyLoadReference<Texture2D> none;
        public LazyLoadReference<Material> other;
    }

    /// <summary>Pose, LazyLoadReference and the batch GameObject calls, as
    /// tests/projects/coreapis measured them.</summary>
    [Collection("Frames")]
    public class CoreApisTests
    {
        [Fact]
        public void PoseCompositionMatchesTheMeasuredRotation()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var a = new Pose(new Vector3(1, 2, 3), new Quaternion(0.1f, 0.2f, 0.3f, 0.9273618f));
            var lhs = new Pose(new Vector3(-1, 0.5f, 4), new Quaternion(-0.5f, 0.5f, -0.5f, -0.5f));
            var by = a.GetTransformedBy(lhs);
            Assert.Equal(lhs.position + lhs.rotation * a.position, by.position);
            // The rotation of pose1 by pose2 in the coreapis reference.
            Assert.Equal(new Quaternion(
                BitConverter.UInt32BitsToSingle(0xBE87012E),
                BitConverter.UInt32BitsToSingle(0x3EED6795),
                BitConverter.UInt32BitsToSingle(0xBF438097),
                BitConverter.UInt32BitsToSingle(0xBEBA3462)), by.rotation);
            Assert.Equal(a.rotation * Vector3.forward, a.forward);
            Assert.Equal("((1.00, 2.00, 3.00), (0.10000, 0.20000, 0.30000, 0.92736))", a.ToString());
            Assert.Equal("((1.0, 2.0, 3.0), (0.1, 0.2, 0.3, 0.9))", a.ToString("F1"));
            // == compares the position approximately and the rotation exactly; Equals is exact.
            var near = new Pose(a.position + new Vector3(1e-6f, 0, 0), a.rotation);
            Assert.True(a == near);
            Assert.False(a.Equals(near));
            Assert.False(a == new Pose(a.position, new Quaternion(-0.1f, -0.2f, -0.3f, -0.9273618f)));
            Assert.False(Pose.identity == default);
            Assert.Equal(1065353216, Pose.identity.GetHashCode());
        }

        [Fact]
        public void LazyReferencesHoldIdsAndAcceptOnlyPersistentAssets()
        {
            var runtime = new Texture2D(1, 1);
            Assert.Throws<ArgumentException>(() => new LazyLoadReference<Texture2D>(runtime));
            LazyLoadReference<Texture2D> byId = runtime.GetInstanceID();
            Assert.True(byId.isSet);
            Assert.False(byId.isBroken);
            Assert.Same(runtime, byId.asset);
            LazyLoadReference<Material> wrong = runtime.GetInstanceID();
            Assert.Throws<InvalidCastException>(() => wrong.asset);
            Object.DestroyImmediate(runtime);
            Assert.True(byId.isBroken);
            Assert.Null(byId.asset);
            var unset = new LazyLoadReference<Material>(0);
            Assert.False(unset.isSet);
            Assert.False(unset.isBroken);
            Assert.False(new LazyLoadReference<Material>((Material)null).isSet);
        }

        sealed class OneAsset : IReferenceResolver
        {
            internal Object Asset;
            public Object Resolve(ObjectRef reference, Type expected) => reference.Guid == "aa" ? Asset : null;
        }

        [Fact]
        public void LazyReferencesReadAsObjectReferences()
        {
            var material = new Texture2D(1, 1);
            var sample = ScriptableObject.CreateInstance<LazySample>();
            new YamlReader(new OneAsset { Asset = material }).ReadScriptObject(sample, TestYaml.DocumentBody(@"
MonoBehaviour:
  mat: {fileID: 2100000, guid: aa, type: 2}
  none: {fileID: 0}
  other: {fileID: 2100000, guid: bb, type: 2}
"));
            Assert.Equal(material.GetInstanceID(), sample.mat.instanceID);
            Assert.False(sample.none.isSet);
            // A reference to a missing asset is set and broken.
            Assert.True(sample.other.isSet);
            Assert.True(sample.other.isBroken);
            Assert.Null(sample.other.asset);
            Assert.Equal("{\"mat\":{\"instanceID\":" + material.GetInstanceID() + "},\"none\":{\"instanceID\":0},\"other\":{\"instanceID\":" + sample.other.instanceID + "}}",
                JsonUtility.ToJson(sample));
            // On 6000.0 (lazyinstance yamlSave.*), saving preserves loaded broken external
            // references ({fileID, guid, type}) and writes {fileID: 0} for unmapped nonzero IDs.
            // Unmeasured release families keep throwing NotSupportedException.
            if (Compat.SceneFileInstanceIdsMeasured)
            {
                string yaml = UnityYamlWriter.Write(new Object[] { sample });
                Assert.Contains("mat: {fileID: 0}", yaml);
                Assert.Contains("none: {fileID: 0}", yaml);
                Assert.Contains("other: {fileID: 2100000, guid: bb, type: 2}", yaml);

                // Unmapped positive/negative arbitrary IDs and destroyed runtime IDs serialize as {fileID: 0}.
                var destroyed = new Texture2D(1, 1);
                int destroyedId = destroyed.GetInstanceID();
                Object.DestroyImmediate(destroyed);
                sample.mat = new LazyLoadReference<Texture2D>(123456);
                sample.none = new LazyLoadReference<Texture2D>(destroyedId);
                sample.other = new LazyLoadReference<Material>(-789012);
                string unmappedYaml = UnityYamlWriter.Write(new Object[] { sample });
                Assert.Contains("mat: {fileID: 0}", unmappedYaml);
                Assert.Contains("none: {fileID: 0}", unmappedYaml);
                Assert.Contains("other: {fileID: 0}", unmappedYaml);

                // Unresolved AssetBundle pseudo-GUIDs serialize as {fileID: 0} rather than leaking "bundle:...".
                int bundleMissingId = ObjectRegistry.MissingId(new ObjectRef(12345, "bundle:CAB-missing", 0));
                sample.other = new LazyLoadReference<Material>(bundleMissingId);
                Assert.Contains("other: {fileID: 0}", UnityYamlWriter.Write(new Object[] { sample }));

                // Same missing target reuses the same positive instance ID; distinct types stay distinct.
                int idA1 = ObjectRegistry.MissingId(new ObjectRef(2100000, "cc", 2));
                int idA2 = ObjectRegistry.MissingId(new ObjectRef(2100000, "cc", 2));
                int idB = ObjectRegistry.MissingId(new ObjectRef(2100000, "cc", 3));
                Assert.True(idA1 > 0);
                Assert.Equal(idA1, idA2);
                Assert.NotEqual(idA1, idB);
                Assert.True(ObjectRegistry.TryGetMissingReference(idB, out var missingB));
                Assert.Equal(3, missingB.Type);
            }
            else
            {
                var saveError = Assert.Throws<NotSupportedException>(() => UnityYamlWriter.Write(new Object[] { sample }));
                Assert.Contains("unresolved LazyLoadReference", saveError.Message);
            }
            Object.DestroyImmediate(sample);
            Object.DestroyImmediate(material);
        }

        [Fact]
        public void SetGameObjectsActiveSetsEachInOrderAndSkipsOtherIds()
        {
            var a = new GameObject("batch-a");
            a.AddComponent<RecordsActivation>();
            var b = new GameObject("batch-b");
            b.AddComponent<RecordsActivation>();
            RecordsActivation.Log.Clear();
            GameObject.SetGameObjectsActive(new[] { b.GetInstanceID(), 0, a.transform.GetInstanceID(), a.GetInstanceID(), a.GetInstanceID() }, false);
            Assert.Equal(new[] { "OnDisable batch-b", "OnDisable batch-a" }, RecordsActivation.Log);
            Assert.Throws<ArgumentException>(() => GameObject.SetGameObjectsActive(default(NativeArray<int>), true));
            using (var ids = new NativeArray<int>(new[] { a.GetInstanceID() }, Allocator.Persistent))
                GameObject.SetGameObjectsActive(ids, true);
            Assert.True(a.activeSelf);
            Assert.False(b.activeSelf);
            Object.DestroyImmediate(a);
            Object.DestroyImmediate(b);
        }

        [Fact]
        public void InstantiateGameObjectsWakesEachCopyInTurn()
        {
            var parent = new GameObject("batch-parent");
            parent.transform.localScale = new Vector3(2, 2, 2);
            var source = new GameObject("batch-src");
            source.transform.SetParent(parent.transform, false);
            source.transform.localPosition = new Vector3(1, 0, 0);
            source.AddComponent<RecordsActivation>();
            var child = new GameObject("batch-child");
            child.transform.SetParent(source.transform, false);
            child.AddComponent<RecordsActivation>();
            RecordsActivation.Log.Clear();
            var ids = new NativeArray<int>(2, Allocator.Persistent);
            var transforms = new NativeArray<int>(2, Allocator.Persistent);
            GameObject.InstantiateGameObjects(source.GetInstanceID(), 2, ids, transforms);
            Assert.Equal(new[] { "Awake batch-src(Clone)", "OnEnable batch-src(Clone)", "Awake batch-child", "OnEnable batch-child",
                                 "Awake batch-src(Clone)", "OnEnable batch-src(Clone)", "Awake batch-child", "OnEnable batch-child" }, RecordsActivation.Log);
            var firstCopy = (GameObject)Resources.InstanceIDToObject(ids[0]);
            var copy = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Assert.Same(copy.transform, Resources.InstanceIDToObject(transforms[1]));
            Assert.Null(copy.transform.parent);
            Assert.Equal(new Vector3(1, 0, 0), copy.transform.position);
            Assert.Throws<ArgumentException>(() => GameObject.InstantiateGameObjects(source.GetInstanceID(), 3, ids, transforms));
            GameObject.InstantiateGameObjects(source.transform.GetInstanceID(), 2, ids, transforms);
            Assert.Equal(0, ids[0]);
            Assert.Equal(0, transforms[1]);
            ids.Dispose();
            transforms.Dispose();
            Object.DestroyImmediate(firstCopy);
            Object.DestroyImmediate(copy);
            Object.DestroyImmediate(parent);
        }

        static void RunOffMainThread(Action action)
        {
            Exception caught = null;
            var thread = new System.Threading.Thread(() =>
            {
                try { action(); }
                catch (Exception ex) { caught = ex; }
            });
            thread.Start();
            thread.Join();
            if (caught != null)
                System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(caught).Throw();
        }

        [Fact]
        public void BatchGameObjectOpsEnforceMainThreadOnlyWhenNonEmptyOnMeasuredRelease()
        {
            var mainField = typeof(PlayerLoopDriver).GetField("s_MainThreadId",
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var previousMainThread = mainField.GetValue(null);
            mainField.SetValue(null, Environment.CurrentManagedThreadId);
            using var empty = new NativeArray<int>(0, Allocator.Persistent);
            using var one = new NativeArray<int>(new[] { 0 }, Allocator.Persistent);
            using var two = new NativeArray<int>(2, Allocator.Persistent);
            try
            {
                // Empty SetGameObjectsActive and count==0 InstantiateGameObjects return before the main-thread check.
                RunOffMainThread(() =>
                {
                    GameObject.SetGameObjectsActive(empty, true);
                    GameObject.SetGameObjectsActive(ReadOnlySpan<int>.Empty, false);
                    GameObject.InstantiateGameObjects(0, 0, two, two);
                });

                if (Compat.ActivationOrderMeasured)
                {
                    var ex1 = Assert.Throws<UnityException>(() =>
                        RunOffMainThread(() => GameObject.SetGameObjectsActive(one, true)));
                    Assert.StartsWith("SetGameObjectsActive can only be called from the main thread.", ex1.Message);

                    var ex2 = Assert.Throws<UnityException>(() =>
                        RunOffMainThread(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)new[] { 0 }, false)));
                    Assert.StartsWith("SetGameObjectsActive can only be called from the main thread.", ex2.Message);

                    var ex3 = Assert.Throws<UnityException>(() =>
                        RunOffMainThread(() => GameObject.InstantiateGameObjects(0, 1, one, one)));
                    Assert.StartsWith("InstantiateGameObjects can only be called from the main thread.", ex3.Message);
                }
                else
                {
                    RunOffMainThread(() =>
                    {
                        GameObject.SetGameObjectsActive(one, true);
                        GameObject.SetGameObjectsActive((ReadOnlySpan<int>)new[] { 0 }, false);
                        GameObject.InstantiateGameObjects(0, 1, one, one);
                    });
                }

                // Explicit unmeasured release keeps prior fallback (no main-thread throw for invalid/0 IDs).
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    RunOffMainThread(() =>
                    {
                        GameObject.SetGameObjectsActive(one, true);
                        GameObject.InstantiateGameObjects(0, 1, one, one);
                    });
                }
            }
            finally
            {
                mainField.SetValue(null, previousMainThread);
            }
        }

        [Fact]
        public void InstantiateGameObjectsPerCopyDefaultSceneAndValidation()
        {
            var initial = SceneManager.GetActiveScene();
            var other = SceneManager.CreateScene("BatchOpsOtherScene");
            var third = SceneManager.CreateScene("BatchOpsThirdScene");
            var src = new GameObject("batch-scene-src");
            src.AddComponent<RecordsActivation>();

            var ids = new NativeArray<int>(2, Allocator.Persistent);
            var trs = new NativeArray<int>(2, Allocator.Persistent);
            try
            {
                // count == 0 leaves pre-filled arrays untouched even when Length != 0; negative count throws.
                ids[0] = 777; ids[1] = 778; trs[0] = 887; trs[1] = 888;
                GameObject.InstantiateGameObjects(src.GetInstanceID(), 0, ids, trs);
                Assert.Equal(777, ids[0]);
                Assert.Equal(888, trs[1]);
                Assert.Throws<ArgumentException>(() => GameObject.InstantiateGameObjects(src.GetInstanceID(), -1, ids, trs));
                Assert.Throws<ArgumentException>(() => GameObject.InstantiateGameObjects(src.GetInstanceID(), 2, default, trs));
                Assert.Throws<ArgumentException>(() => GameObject.InstantiateGameObjects(src.GetInstanceID(), 2, ids, default));

                // Default destinationScene: copy 0 switches active scene, copy 1 follows on 6000.0, stays on initial on unmeasured.
                int calls = 0;
                int seenDuringCopy0 = 0;
                int seenPrevDuringCopy1 = 0;
                ids[0] = 777; ids[1] = 778; trs[0] = 887; trs[1] = 888;
                RecordsActivation.Hook = (_, cb) =>
                {
                    if (cb != "Awake") return;
                    if (calls == 0)
                    {
                        seenDuringCopy0 = ids[0];
                        SceneManager.SetActiveScene(other);
                    }
                    else if (calls == 1)
                    {
                        seenPrevDuringCopy1 = ids[0];
                    }
                    calls++;
                };
                GameObject.InstantiateGameObjects(src.GetInstanceID(), 2, ids, trs);
                RecordsActivation.Hook = null;

                Assert.Equal(777, seenDuringCopy0);
                Assert.Equal(ids[0], seenPrevDuringCopy1);
                var c0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
                var c1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
                Assert.Equal(initial.name, c0.scene.name);
                Assert.Equal(Compat.ActivationOrderMeasured ? other.name : initial.name, c1.scene.name);
                Object.DestroyImmediate(c0);
                Object.DestroyImmediate(c1);
                SceneManager.SetActiveScene(initial);

                // Explicit destinationScene stays fixed across copies even when active scene changes.
                calls = 0;
                RecordsActivation.Hook = (_, cb) =>
                {
                    if (cb == "Awake" && calls++ == 0) SceneManager.SetActiveScene(third);
                };
                GameObject.InstantiateGameObjects(src.GetInstanceID(), 2, ids, trs, other);
                RecordsActivation.Hook = null;
                c0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
                c1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
                Assert.Equal(other.name, c0.scene.name);
                Assert.Equal(other.name, c1.scene.name);
                Object.DestroyImmediate(c0);
                Object.DestroyImmediate(c1);
                SceneManager.SetActiveScene(initial);

                // Explicit unmeasured release resolves default scene once before the loop.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    calls = 0;
                    RecordsActivation.Hook = (_, cb) =>
                    {
                        if (cb == "Awake" && calls++ == 0) SceneManager.SetActiveScene(other);
                    };
                    GameObject.InstantiateGameObjects(src.GetInstanceID(), 2, ids, trs);
                    RecordsActivation.Hook = null;
                    c0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
                    c1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
                    Assert.Equal(initial.name, c0.scene.name);
                    Assert.Equal(initial.name, c1.scene.name);
                    Object.DestroyImmediate(c0);
                    Object.DestroyImmediate(c1);
                    SceneManager.SetActiveScene(initial);
                }
            }
            finally
            {
                RecordsActivation.Hook = null;
                ids.Dispose();
                trs.Dispose();
                Object.DestroyImmediate(src);
                SceneManagerInternal.Close(other.Data, remove: true);
                SceneManagerInternal.Close(third.Data, remove: true);
            }
        }

        [Fact]
        public void SetGameObjectsActiveReentrantAndDestroyLaterState()
        {
            var r0 = new GameObject("batch-reent-0");
            r0.AddComponent<RecordsActivation>();
            var r1 = new GameObject("batch-reent-1");
            r1.AddComponent<RecordsActivation>();

            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new CapturingLogHandler(logs);
            bool reentered = false;
            try
            {
                RecordsActivation.Hook = (rec, cb) =>
                {
                    if (cb == "OnDisable" && ReferenceEquals(rec.gameObject, r0) && !reentered)
                    {
                        reentered = true;
                        r0.SetActive(true);
                    }
                };
                GameObject.SetGameObjectsActive((ReadOnlySpan<int>)new[] { r0.GetInstanceID(), r1.GetInstanceID() }, false);
            }
            finally
            {
                RecordsActivation.Hook = null;
                Debug.unityLogger.logHandler = prevHandler;
            }
            if (Compat.DestroyPhasesMeasured)
            {
                Assert.Contains(logs, m => m.Contains("GameObject is already being activated or deactivated."));
                Assert.True(r0.activeSelf);
            }
            Assert.False(r1.activeSelf);

            var d0 = new GameObject("batch-dest-0");
            d0.AddComponent<RecordsActivation>();
            var d1 = new GameObject("batch-dest-1");
            d1.AddComponent<RecordsActivation>();
            bool? d1ActiveSelfInDisable = null;
            try
            {
                RecordsActivation.Hook = (rec, cb) =>
                {
                    if (cb == "OnDisable" && ReferenceEquals(rec.gameObject, d0) && d1 != null)
                        Object.DestroyImmediate(d1);
                    else if (cb == "OnDisable" && ReferenceEquals(rec.gameObject, d1))
                        d1ActiveSelfInDisable = d1.activeSelf;
                };
                GameObject.SetGameObjectsActive((ReadOnlySpan<int>)new[] { d0.GetInstanceID(), d1.GetInstanceID() }, false);
            }
            finally
            {
                RecordsActivation.Hook = null;
                Object.DestroyImmediate(r0);
                Object.DestroyImmediate(r1);
                Object.DestroyImmediate(d0);
            }
            Assert.Equal(Compat.DestroyPhasesMeasured ? false : true, d1ActiveSelfInDisable);
        }

        sealed class DeactivateSelfOnInvisible : MonoBehaviour
        {
            internal int InvisibleCount;
            internal bool DeactivateSelf;
            internal bool ReactivateAfterDeactivate;

            void OnBecameInvisible()
            {
                InvisibleCount++;
                if (DeactivateSelf) gameObject.SetActive(false);
                if (ReactivateAfterDeactivate) gameObject.SetActive(true);
            }
        }

        [Fact]
        public void SetActiveFalseOnChildDuringParentDeactivationOrDestroy_DoesNotLogReentrancyError()
        {
            var logs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new CapturingLogHandler(logs);
            GameObject parent = null;
            GameObject child = null;
            GameObject destroyParent = null;
            GameObject enableRoot = null;
            try
            {
                // 1. Child with visible Renderer calling SetActive(false) from OnBecameInvisible
                //    during parent.SetActive(false): ancestor is already inactive, so no error.
                parent = new GameObject("parent-vis");
                child = new GameObject("child-vis");
                child.transform.SetParent(parent.transform, false);
                var renderer = child.AddComponent<MeshRenderer>();
                var listener = child.AddComponent<DeactivateSelfOnInvisible>();
                listener.DeactivateSelf = true;
                renderer.SetVisible(true);

                parent.SetActive(false);

                Assert.Equal(1, listener.InvisibleCount);
                Assert.False(child.activeSelf);
                Assert.DoesNotContain(logs, m => m.Contains("GameObject is already being activated or deactivated."));

                // 2. Same pattern during DestroyImmediate(parent): 0 errors.
                destroyParent = new GameObject("parent-destroy-vis");
                var destroyChild = new GameObject("child-destroy-vis");
                destroyChild.transform.SetParent(destroyParent.transform, false);
                var destroyRenderer = destroyChild.AddComponent<MeshRenderer>();
                var destroyListener = destroyChild.AddComponent<DeactivateSelfOnInvisible>();
                destroyListener.DeactivateSelf = true;
                destroyRenderer.SetVisible(true);

                Object.DestroyImmediate(destroyParent);
                destroyParent = null;

                Assert.Equal(1, destroyListener.InvisibleCount);
                Assert.DoesNotContain(logs, m => m.Contains("GameObject is already being activated or deactivated."));

                // 3. Negative control: deactivating then re-activating the child inside its
                //    OnBecameInvisible during parent.SetActive(false) still logs the re-entrancy error.
                child.SetActive(true);
                parent.SetActive(true);
                renderer.SetVisible(true);
                listener.ReactivateAfterDeactivate = true;
                parent.SetActive(false);
                if (Compat.DestroyPhasesMeasured)
                {
                    Assert.Contains(logs, m => m.Contains("GameObject is already being activated or deactivated."));
                    Assert.True(child.activeSelf);
                }

                // 4. Negative control: SetActive(false) inside a re-activation OnEnable (already
                //    awakened, active in hierarchy) still logs the re-entrancy error.
                logs.Clear();
                enableRoot = new GameObject("enable-reent-root");
                enableRoot.AddComponent<RecordsActivation>();
                enableRoot.SetActive(false);
                bool hitEnable = false;
                RecordsActivation.Hook = (rec, cb) =>
                {
                    if (cb == "OnEnable" && ReferenceEquals(rec.gameObject, enableRoot) && !hitEnable)
                    {
                        hitEnable = true;
                        enableRoot.SetActive(false);
                    }
                };
                enableRoot.SetActive(true);
                Assert.True(hitEnable);
                if (Compat.DestroyPhasesMeasured)
                    Assert.Contains(logs, m => m.Contains("GameObject is already being activated or deactivated."));
            }
            finally
            {
                RecordsActivation.Hook = null;
                Debug.unityLogger.logHandler = prevHandler;
                if (parent != null) Object.DestroyImmediate(parent);
                if (destroyParent != null) Object.DestroyImmediate(destroyParent);
                if (enableRoot != null) Object.DestroyImmediate(enableRoot);
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly List<string> m_Logs;
            internal CapturingLogHandler(List<string> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                m_Logs.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, Object context) => m_Logs.Add(exception.ToString());
        }
    }
}
