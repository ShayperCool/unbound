using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class PhysicsShapeMatrixAndContactRegressionTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Physics.ContactEventDelegate> m_ContactHandlers = new List<Physics.ContactEventDelegate>();
        readonly Vector3 m_SavedGravity = Physics.gravity;
        readonly SimulationMode m_SavedSimMode = Physics.simulationMode;
        readonly bool m_SavedAutoSync = Physics.autoSyncTransforms;
        readonly bool m_SavedInvokeCallbacks = Physics.invokeCollisionCallbacks;
        readonly bool m_SavedReuseCallbacks = Physics.reuseCollisionCallbacks;

        public PhysicsShapeMatrixAndContactRegressionTests()
        {
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = Vector3.zero;
            Physics.autoSyncTransforms = false;
            Physics.invokeCollisionCallbacks = true;
        }

        public void Dispose()
        {
            foreach (var h in m_ContactHandlers) Physics.ContactEvent -= h;
            foreach (var go in m_Objects)
                if (go != null) Object.DestroyImmediate(go);
            Physics.gravity = m_SavedGravity;
            Physics.simulationMode = m_SavedSimMode;
            Physics.autoSyncTransforms = m_SavedAutoSync;
            Physics.invokeCollisionCallbacks = m_SavedInvokeCallbacks;
            Physics.reuseCollisionCallbacks = m_SavedReuseCallbacks;
        }

        GameObject Track(string name)
        {
            var go = new GameObject(name);
            m_Objects.Add(go);
            return go;
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly List<string> m_Errors;
            internal CapturingLogHandler(List<string> errors) => m_Errors = errors;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Error || logType == LogType.Exception || logType == LogType.Assert)
                    m_Errors.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            }
            public void LogException(Exception exception, Object context) => m_Errors.Add(exception.ToString());
        }

        sealed class TriggerRecorder : MonoBehaviour
        {
            internal Collider Filter;
            internal int EnterCount;
            internal int ExitCount;
            internal Action OnEnterAction;

            void OnTriggerEnter(Collider other)
            {
                if (Filter != null && !ReferenceEquals(other, Filter)) return;
                EnterCount++;
                OnEnterAction?.Invoke();
            }

            void OnTriggerExit(Collider other)
            {
                if (Filter != null && !ReferenceEquals(other, Filter)) return;
                ExitCount++;
            }
        }

        sealed class CollisionRecorder : MonoBehaviour
        {
            internal int EnterCount;
            internal int ExitCount;
            internal int MinEnterContacts = int.MaxValue;
            internal int LastExitContacts = -1;
            internal float FirstNormalMagnitude;
            internal Vector3 FirstNormal;

            void OnCollisionEnter(Collision c)
            {
                EnterCount++;
                if (c.contactCount < MinEnterContacts) MinEnterContacts = c.contactCount;
                // Deliberately index c.contacts[0] as user scripts do in Unity.
                FirstNormal = c.contacts[0].normal;
                FirstNormalMagnitude = FirstNormal.magnitude;
            }

            void OnCollisionExit(Collision c)
            {
                ExitCount++;
                LastExitContacts = c.contactCount;
            }
        }

        [Fact]
        public void SameShapeMatrix_ComparesTranslationAndRejectsNaN()
        {
            var identity = Matrix4x4.identity;
            Assert.True(PhysicsWorld.SameShapeMatrix(identity, Matrix4x4.TRS(Vector3.zero, Quaternion.identity, Vector3.one)));
            Assert.False(PhysicsWorld.SameShapeMatrix(identity, Matrix4x4.TRS(new Vector3(0.01f, 0f, 0f), Quaternion.identity, Vector3.one)));
            Assert.False(PhysicsWorld.SameShapeMatrix(identity, Matrix4x4.TRS(new Vector3(0f, -0.01f, 0f), Quaternion.identity, Vector3.one)));
            Assert.False(PhysicsWorld.SameShapeMatrix(identity, Matrix4x4.TRS(new Vector3(0f, 0f, 0.01f), Quaternion.identity, Vector3.one)));

            var nanPos = identity;
            nanPos.m03 = float.NaN;
            Assert.False(PhysicsWorld.SameShapeMatrix(identity, nanPos));
            Assert.False(PhysicsWorld.SameShapeMatrix(nanPos, nanPos));
        }

        [Fact]
        public void ChildBoxCollider_TranslateLocalPositionOnly_UnderKinematicRigidbody_UpdatesShapePoseAndCallbacks()
        {
            var parent = Track("kinematic-parent");
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = true;
            rb.useGravity = false;

            var child = new GameObject("child-box");
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = Vector3.zero;
            child.transform.localRotation = Quaternion.identity;
            child.transform.localScale = Vector3.one;
            var childBox = child.AddComponent<BoxCollider>();

            var oldTriggerGo = Track("old-pos-trigger");
            oldTriggerGo.transform.position = Vector3.zero;
            var oldTrigCol = oldTriggerGo.AddComponent<BoxCollider>();
            oldTrigCol.isTrigger = true;
            var oldTrigRec = oldTriggerGo.AddComponent<TriggerRecorder>();
            oldTrigRec.Filter = childBox;

            var newTriggerGo = Track("new-pos-trigger");
            newTriggerGo.transform.position = new Vector3(5f, 0f, 0f);
            var newTrigCol = newTriggerGo.AddComponent<BoxCollider>();
            newTrigCol.isTrigger = true;
            var newTrigRec = newTriggerGo.AddComponent<TriggerRecorder>();
            newTrigRec.Filter = childBox;

            var dynamicTarget = Track("new-pos-dynamic");
            dynamicTarget.transform.position = new Vector3(5f, 0f, 0f);
            dynamicTarget.AddComponent<BoxCollider>();
            var targetRb = dynamicTarget.AddComponent<Rigidbody>();
            targetRb.useGravity = false;
            var targetColRec = dynamicTarget.AddComponent<CollisionRecorder>();

            Physics.SyncTransforms();
            Physics.Simulate(0.02f);

            Assert.True(Physics.CheckSphere(Vector3.zero, 0.2f, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore), "Expected hit at initial localPosition.");
            Assert.Equal(1, oldTrigRec.EnterCount);
            Assert.Equal(0, newTrigRec.EnterCount);
            Assert.Equal(0, targetColRec.EnterCount);

            // Translate ONLY localPosition (rotation and scale unchanged) along X, then Y, then Z.
            child.transform.localPosition = new Vector3(5f, 0f, 0f);
            Physics.SyncTransforms();
            Physics.Simulate(0.02f);

            Assert.False(Physics.CheckSphere(Vector3.zero, 0.2f, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore), "Child collider must no longer hit at old position.");
            Assert.True(Physics.CheckSphere(new Vector3(5f, 0f, 0f), 0.2f, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore), "Child collider must hit at new X position.");
            Assert.Equal(1, oldTrigRec.ExitCount);
            Assert.Equal(1, newTrigRec.EnterCount);
            Assert.Equal(1, targetColRec.EnterCount);
            Assert.True(targetColRec.MinEnterContacts > 0);
            Assert.InRange(targetColRec.FirstNormalMagnitude, 0.99f, 1.01f);

            // Verify Y and Z translation components are also synced.
            child.transform.localPosition = new Vector3(5f, 4f, 0f);
            Physics.SyncTransforms();
            Assert.DoesNotContain(childBox, Physics.OverlapSphere(new Vector3(5f, 0f, 0f), 0.2f));
            Assert.Contains(childBox, Physics.OverlapSphere(new Vector3(5f, 4f, 0f), 0.2f));

            child.transform.localPosition = new Vector3(5f, 4f, -3f);
            Physics.SyncTransforms();
            Assert.DoesNotContain(childBox, Physics.OverlapSphere(new Vector3(5f, 4f, 0f), 0.2f));
            Assert.Contains(childBox, Physics.OverlapSphere(new Vector3(5f, 4f, -3f), 0.2f));
        }

        [Fact]
        public void ChildBoxCollider_TranslateLocalPositionOnly_UnderDynamicRigidbody_UpdatesShapePose()
        {
            var parent = Track("dynamic-parent");
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = false;
            rb.useGravity = false;
            rb.constraints = RigidbodyConstraints.FreezeAll;

            var child = new GameObject("child-box");
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = Vector3.zero;
            child.AddComponent<BoxCollider>();

            Physics.SyncTransforms();
            Assert.True(Physics.CheckSphere(Vector3.zero, 0.2f));
            Assert.False(Physics.CheckSphere(new Vector3(6f, 0f, 0f), 0.2f));

            child.transform.localPosition = new Vector3(6f, 0f, 0f);
            Physics.SyncTransforms();

            Assert.False(Physics.CheckSphere(Vector3.zero, 0.2f), "Dynamic child collider must no longer hit at old position.");
            Assert.True(Physics.CheckSphere(new Vector3(6f, 0f, 0f), 0.2f), "Dynamic child collider must hit at new position.");
        }

        [Fact]
        public void ChildBoxCollider_UnchangedMatrix_IsNoOpAndPreservesShapeHandle()
        {
            var parent = Track("noop-parent");
            var rb = parent.AddComponent<Rigidbody>();
            rb.isKinematic = true;
            rb.useGravity = false;

            var child = new GameObject("child-box");
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(2f, -1f, 3f);
            var box = child.AddComponent<BoxCollider>();

            Physics.SyncTransforms();
            ulong shapeBefore = box.m_Shape;
            Assert.NotEqual(0UL, shapeBefore);
            Assert.True(Physics.CheckSphere(new Vector3(2f, -1f, 3f), 0.2f));

            // Dirty transform version without changing the body-relative matrix.
            child.transform.localPosition = new Vector3(2f, -1f, 3f);
            Physics.SyncTransforms();

            Assert.Equal(shapeBefore, box.m_Shape);
            Assert.True(Physics.CheckSphere(new Vector3(2f, -1f, 3f), 0.2f));
        }

        [Theory]
        [InlineData(false, false)]
        [InlineData(true, false)]
        [InlineData(false, true)]
        [InlineData(true, true)]
        public void OnCollisionEnter_SameStepTriggerRebuildingWallShape_PreservesContacts(bool reuseCallbacks, bool withContactEvent)
        {
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            Debug.unityLogger.logHandler = new CapturingLogHandler(errors);
            if (withContactEvent)
            {
                Physics.ContactEventDelegate handler = (_, _) => { };
                m_ContactHandlers.Add(handler);
                Physics.ContactEvent += handler;
            }
            try
            {
                var bodyGo = Track("body-a");
                bodyGo.transform.position = Vector3.zero;
                var bodyCol = bodyGo.AddComponent<BoxCollider>();
                bodyCol.providesContacts = false;
                var rb = bodyGo.AddComponent<Rigidbody>();
                rb.useGravity = false;
                var bodyRec = bodyGo.AddComponent<CollisionRecorder>();

                // Toggling MeshCollider.convex on the static wall inside OnTriggerEnter and
                // syncing transforms replaces the static actor and PxShape (scrubbing its live
                // contact slot) while keeping the pair active in PairSlots. Without buffering
                // collision contacts before trigger callbacks run, OnCollisionEnter fires with
                // 0 contacts and user scripts indexing c.contacts[0] throw IndexOutOfRangeException.
                var cubeMesh = new Mesh
                {
                    vertices = new[]
                    {
                        new Vector3(-0.5f, -0.5f, -0.5f), new Vector3(0.5f, -0.5f, -0.5f),
                        new Vector3(0.5f, 0.5f, -0.5f), new Vector3(-0.5f, 0.5f, -0.5f),
                        new Vector3(-0.5f, -0.5f, 0.5f), new Vector3(0.5f, -0.5f, 0.5f),
                        new Vector3(0.5f, 0.5f, 0.5f), new Vector3(-0.5f, 0.5f, 0.5f),
                    },
                    triangles = new[]
                    {
                        0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7,
                        0, 1, 5, 0, 5, 4, 2, 3, 7, 2, 7, 6,
                        0, 4, 7, 0, 7, 3, 1, 2, 6, 1, 6, 5,
                    },
                };
                var wallGo = Track("wall-rebuilt-shape");
                wallGo.transform.position = new Vector3(0.5f, 0f, 0f);
                var wallCol = wallGo.AddComponent<MeshCollider>();
                wallCol.sharedMesh = cubeMesh;
                wallCol.convex = true;
                wallCol.providesContacts = false;
                var wallRec = wallGo.AddComponent<CollisionRecorder>();

                var triggerGo = Track("trigger-mutator");
                triggerGo.transform.position = Vector3.zero;
                var trigCol = triggerGo.AddComponent<BoxCollider>();
                trigCol.isTrigger = true;
                var trigRec = triggerGo.AddComponent<TriggerRecorder>();
                trigRec.OnEnterAction = () =>
                {
                    wallCol.convex = false;
                    wallGo.transform.localScale = new Vector3(1.1f, 1.1f, 1.1f);
                    Physics.SyncTransforms();
                };

                Physics.SyncTransforms();
                errors.Clear();
                Physics.Simulate(0.02f);

                Assert.Equal(1, trigRec.EnterCount);
                Assert.Equal(1, bodyRec.EnterCount);
                Assert.Equal(1, wallRec.EnterCount);
                Assert.True(bodyRec.MinEnterContacts > 0, $"body received {bodyRec.MinEnterContacts} contacts");
                Assert.True(wallRec.MinEnterContacts > 0, $"wall received {wallRec.MinEnterContacts} contacts");
                Assert.InRange(bodyRec.FirstNormalMagnitude, 0.99f, 1.01f);
                Assert.InRange(wallRec.FirstNormalMagnitude, 0.99f, 1.01f);
                Assert.Empty(errors);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OnCollisionEnter_SameStepTriggerDisablingWallCollider_PreservesContacts(bool reuseCallbacks)
        {
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            Debug.unityLogger.logHandler = new CapturingLogHandler(errors);
            try
            {
                var bodyGo = Track("body-disable-wall");
                bodyGo.transform.position = Vector3.zero;
                bodyGo.AddComponent<BoxCollider>();
                var rb = bodyGo.AddComponent<Rigidbody>();
                rb.useGravity = false;
                var bodyRec = bodyGo.AddComponent<CollisionRecorder>();

                var wallGo = Track("wall-disable-col");
                wallGo.transform.position = new Vector3(0.5f, 0f, 0f);
                var wallCol = wallGo.AddComponent<BoxCollider>();
                var wallRec = wallGo.AddComponent<CollisionRecorder>();

                var triggerGo = Track("trigger-disable-wall");
                triggerGo.transform.position = Vector3.zero;
                var trigCol = triggerGo.AddComponent<BoxCollider>();
                trigCol.isTrigger = true;
                var trigRec = triggerGo.AddComponent<TriggerRecorder>();
                trigRec.OnEnterAction = () => wallCol.enabled = false;

                Physics.SyncTransforms();
                errors.Clear();
                Physics.Simulate(0.02f);

                Assert.Equal(1, trigRec.EnterCount);
                Assert.Equal(1, bodyRec.EnterCount);
                Assert.Equal(1, wallRec.EnterCount);
                Assert.True(bodyRec.MinEnterContacts > 0, $"body received {bodyRec.MinEnterContacts} contacts");
                Assert.True(wallRec.MinEnterContacts > 0, $"wall received {wallRec.MinEnterContacts} contacts");
                Assert.Empty(errors);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
            }
        }

        [Fact]
        public void OnCollisionEnter_SameStepTriggerDisablingCallbacks_SuppressesCollisionCallbacks()
        {
            var bodyGo = Track("body-disable-cb");
            bodyGo.transform.position = Vector3.zero;
            bodyGo.AddComponent<BoxCollider>();
            var rb = bodyGo.AddComponent<Rigidbody>();
            rb.useGravity = false;
            var bodyRec = bodyGo.AddComponent<CollisionRecorder>();

            var wallGo = Track("wall-disable-cb");
            wallGo.transform.position = new Vector3(0.5f, 0f, 0f);
            wallGo.AddComponent<BoxCollider>();
            var wallRec = wallGo.AddComponent<CollisionRecorder>();

            var triggerGo = Track("trigger-disable-cb");
            triggerGo.transform.position = Vector3.zero;
            var trigCol = triggerGo.AddComponent<BoxCollider>();
            trigCol.isTrigger = true;
            var trigRec = triggerGo.AddComponent<TriggerRecorder>();
            trigRec.OnEnterAction = () => Physics.invokeCollisionCallbacks = false;

            Physics.SyncTransforms();
            Physics.Simulate(0.02f);

            Assert.Equal(1, trigRec.EnterCount);
            Assert.Equal(0, bodyRec.EnterCount);
            Assert.Equal(0, wallRec.EnterCount);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OnCollisionEnter_SameStepTriggerEnablingCallbacks_DeliversCollisionCallbacks(bool withContactEvent)
        {
            Physics.invokeCollisionCallbacks = false;
            if (withContactEvent)
            {
                Physics.ContactEventDelegate handler = (_, _) => { };
                m_ContactHandlers.Add(handler);
                Physics.ContactEvent += handler;
            }

            var bodyGo = Track("body-enable-cb");
            bodyGo.transform.position = Vector3.zero;
            bodyGo.AddComponent<BoxCollider>();
            var rb = bodyGo.AddComponent<Rigidbody>();
            rb.useGravity = false;
            var bodyRec = bodyGo.AddComponent<CollisionRecorder>();

            var wallGo = Track("wall-enable-cb");
            wallGo.transform.position = new Vector3(0.5f, 0f, 0f);
            wallGo.AddComponent<BoxCollider>();
            var wallRec = wallGo.AddComponent<CollisionRecorder>();

            var triggerGo = Track("trigger-enable-cb");
            triggerGo.transform.position = Vector3.zero;
            var trigCol = triggerGo.AddComponent<BoxCollider>();
            trigCol.isTrigger = true;
            var trigRec = triggerGo.AddComponent<TriggerRecorder>();
            trigRec.OnEnterAction = () => Physics.invokeCollisionCallbacks = true;

            Physics.SyncTransforms();
            Physics.Simulate(0.02f);

            Assert.Equal(1, trigRec.EnterCount);
            Assert.Equal(1, bodyRec.EnterCount);
            Assert.Equal(1, wallRec.EnterCount);
            Assert.True(bodyRec.MinEnterContacts > 0, $"body received {bodyRec.MinEnterContacts} contacts");
            Assert.True(wallRec.MinEnterContacts > 0, $"wall received {wallRec.MinEnterContacts} contacts");
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OnCollisionEnter_TerrainTreeExtraShape_PreservesContactsOnTerrainReceiver(bool reuseCallbacks)
        {
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            Debug.unityLogger.logHandler = new CapturingLogHandler(errors);
            try
            {
                var prefab = Track("tree-prefab");
                prefab.transform.position = new Vector3(0f, -1000f, 0f);
                var capsule = prefab.AddComponent<CapsuleCollider>();
                capsule.height = 4f;
                capsule.center = new Vector3(0f, 2f, 0f);
                prefab.SetActive(false);

                var data = new TerrainData { heightmapResolution = 33 };
                data.size = new Vector3(20f, 10f, 20f);
                data.treePrototypes = new[] { new TreePrototype { prefab = prefab } };
                data.SetTreeInstances(new[] { new TreeInstance { position = new Vector3(0.5f, 0f, 0.5f), widthScale = 1f, heightScale = 1f } }, false);

                var terrainGo = Track("terrain-tree-receiver");
                terrainGo.transform.position = new Vector3(-10f, 0f, -10f);
                var terrainCol = terrainGo.AddComponent<TerrainCollider>();
                terrainCol.terrainData = data;
                var terrainRec = terrainGo.AddComponent<CollisionRecorder>();

                // Place dynamic sphere overlapping only the tree capsule at (0, 2, 0), well above the flat terrain surface at y=0.
                var ballGo = Track("tree-ball");
                ballGo.transform.position = new Vector3(0.4f, 2f, 0f);
                var sc = ballGo.AddComponent<SphereCollider>();
                sc.radius = 0.5f;
                var rb = ballGo.AddComponent<Rigidbody>();
                rb.useGravity = false;
                var ballRec = ballGo.AddComponent<CollisionRecorder>();

                Physics.SyncTransforms();
                errors.Clear();
                Physics.Simulate(0.02f);

                Assert.Equal(1, ballRec.EnterCount);
                Assert.Equal(1, terrainRec.EnterCount);
                Assert.True(ballRec.MinEnterContacts > 0, $"ball received {ballRec.MinEnterContacts} contacts");
                Assert.True(terrainRec.MinEnterContacts > 0, $"terrain received {terrainRec.MinEnterContacts} contacts");
                Assert.InRange(terrainRec.FirstNormalMagnitude, 0.99f, 1.01f);
                // Verify the O(1) symmetric peer-query path yields opposite contact normals to the ball.
                Assert.True(Vector3.Dot(ballRec.FirstNormal, terrainRec.FirstNormal) < -0.99f,
                    $"Expected opposite normals, got ball={ballRec.FirstNormal} terrain={terrainRec.FirstNormal}");
                Assert.Empty(errors);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void OnCollisionEnter_FastCcdBounce_DeliversValidContactsWithoutException(bool reuseCallbacks)
        {
            Physics.reuseCollisionCallbacks = reuseCallbacks;
            var prevLogHandler = Debug.unityLogger.logHandler;
            var errors = new List<string>();
            Debug.unityLogger.logHandler = new CapturingLogHandler(errors);
            try
            {
                var mat = new PhysicsMaterial("bouncy")
                {
                    bounciness = 1f,
                    bounceCombine = PhysicsMaterialCombine.Maximum,
                    dynamicFriction = 0f,
                    staticFriction = 0f,
                };

                var wallGo = Track("ccd-wall");
                wallGo.transform.position = new Vector3(1.0f, 0f, 0f);
                var wc = wallGo.AddComponent<BoxCollider>();
                wc.size = new Vector3(0.2f, 10f, 10f);
                wc.sharedMaterial = mat;
                var wallRec = wallGo.AddComponent<CollisionRecorder>();

                var ballGo = Track("ccd-ball");
                ballGo.transform.position = Vector3.zero;
                var sc = ballGo.AddComponent<SphereCollider>();
                sc.radius = 0.25f;
                sc.sharedMaterial = mat;
                var rb = ballGo.AddComponent<Rigidbody>();
                rb.useGravity = false;
                rb.collisionDetectionMode = CollisionDetectionMode.ContinuousDynamic;
                rb.linearVelocity = new Vector3(200f, 0f, 0f);
                var ballRec = ballGo.AddComponent<CollisionRecorder>();

                Physics.SyncTransforms();
                errors.Clear();
                Physics.Simulate(0.02f);

                Assert.Equal(1, ballRec.EnterCount);
                Assert.Equal(1, wallRec.EnterCount);
                Assert.True(ballRec.MinEnterContacts > 0, $"ball received {ballRec.MinEnterContacts} contacts");
                Assert.True(wallRec.MinEnterContacts > 0, $"wall received {wallRec.MinEnterContacts} contacts");
                Assert.InRange(ballRec.FirstNormalMagnitude, 0.99f, 1.01f);
                Assert.InRange(wallRec.FirstNormalMagnitude, 0.99f, 1.01f);
                Assert.Empty(errors);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogHandler;
            }
        }
    }
}
