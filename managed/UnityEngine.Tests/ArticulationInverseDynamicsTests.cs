using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationInverseDynamicsTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationInverseDynamicsTests()
        {
            m_SavedSimMode = Physics.simulationMode;
            m_SavedGravity = Physics.gravity;
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
        }

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
            for (int i = m_Scenes.Count - 1; i >= 0; i--)
                if (m_Scenes[i].IsValid()) SceneManager.UnloadSceneAsync(m_Scenes[i]);
            m_Scenes.Clear();
            PhysicsWorld.Flush();
            Physics.simulationMode = m_SavedSimMode;
            Physics.gravity = m_SavedGravity;
        }

        sealed class LogCapture : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void ArticulationJacobianIndexingAndBoundsMatchContract()
        {
            var j = new ArticulationJacobian(2, 3);
            Assert.Equal(2, j.rows);
            Assert.Equal(3, j.columns);
            Assert.Equal(6, j.elements.Count);
            j[1, 2] = -4.25f;
            Assert.Equal(-4.25f, j[1, 2]);
            Assert.Equal(-4.25f, j.elements[5]);
            Assert.Throws<IndexOutOfRangeException>(() => _ = j[-1, 0]);
            Assert.Throws<IndexOutOfRangeException>(() => _ = j[2, 0]);
            Assert.Throws<IndexOutOfRangeException>(() => _ = j[0, -1]);
            Assert.Throws<IndexOutOfRangeException>(() => _ = j[0, 3]);
            Assert.Throws<IndexOutOfRangeException>(() => j[2, 0] = 1f);
            Assert.Throws<IndexOutOfRangeException>(() => j[0, 3] = 1f);
        }

        [Fact]
        public void LocalPhysicsInverseDynamicsMassFlushAndUtilitiesWork()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtInvDynLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);

            var rootGo = new GameObject("LocalInvRoot");
            SceneManager.MoveGameObjectToScene(rootGo, localScene);
            rootGo.transform.position = new Vector3(0f, 10f, 0f);
            rootGo.AddComponent<BoxCollider>();
            var root = rootGo.AddComponent<ArticulationBody>();
            root.immovable = true;

            var childGo = new GameObject("LocalInvChild");
            childGo.transform.SetParent(rootGo.transform, false);
            childGo.transform.localPosition = new Vector3(0f, 0f, 2f);
            childGo.AddComponent<BoxCollider>();
            var child = childGo.AddComponent<ArticulationBody>();
            child.jointType = ArticulationJointType.RevoluteJoint;
            child.anchorRotation = Quaternion.identity;
            child.mass = 2f;
            child.centerOfMass = new Vector3(0f, 0f, 1f);

            // Initial gravity torque with child at z=+2 around X-axis (mass=2, g=-9.81 -> torque scales with mass).
            var grav1 = new List<float>();
            Assert.Equal(1, root.GetJointGravityForces(grav1));
            Assert.True(Mathf.Abs(grav1[0]) > 10f);

            // Control: mutating child.mass and reading root.GetJointGravityForces flushes child's dirty mass too.
            child.mass = 6f;
            var grav2 = new List<float>();
            Assert.Equal(1, root.GetJointGravityForces(grav2));
            Assert.Equal(grav1[0] * 3f, grav2[0], 2);

            // Control: mutating Physics.gravity takes effect immediately in GetJointGravityForces before Simulate.
            Physics.gravity = new Vector3(0f, -19.62f, 0f);
            var gravDouble = new List<float>();
            Assert.Equal(1, root.GetJointGravityForces(gravDouble));
            Assert.Equal(grav2[0] * 2f, gravDouble[0], 2);
            Physics.gravity = new Vector3(0f, -9.81f, 0f);

            // Dense Jacobian on 1-DOF immovable-root tree: 6 rows x 1 col.
            var jac = default(ArticulationJacobian);
            Assert.Equal(6, root.GetDenseJacobian(ref jac));
            Assert.Equal(6, jac.rows);
            Assert.Equal(1, jac.columns);
            Assert.Equal(6, jac.elements.Count);

            // PublishTransform after SetJointPositions updates rotation from physics pose and snaps back diverged position.
            var rotBefore = childGo.transform.rotation;
            root.SetJointPositions(new List<float> { 1.0f });
            childGo.transform.position = new Vector3(99f, 99f, 99f);
            child.PublishTransform();
            Assert.True(Quaternion.Angle(rotBefore, childGo.transform.rotation) > 45f);
            Assert.Equal(new Vector3(0f, 10f, 2f), childGo.transform.position);

            // GetJointExternalForces(buf, 0f) without pending impulses produces NaN (0 * (1/0)), matching Unity 6000.0.71f1.
            var extZero = new List<float>();
            Assert.Equal(1, root.GetJointExternalForces(extZero, 0f));
            Assert.True(float.IsNaN(extZero[0]));

            // GetClosestPoint with non-finite input returns point safely without crashing.
            var nanPoint = new Vector3(float.NaN, 1f, 2f);
            var nanRes = child.GetClosestPoint(nanPoint);
            Assert.True(float.IsNaN(nanRes.x));

            // SnapAnchorToClosestContact with matchAnchors = true updates both child and parent anchors.
            var parentAnchorBefore = child.parentAnchorPosition;
            child.matchAnchors = true;
            child.SnapAnchorToClosestContact();
            Assert.NotEqual(parentAnchorBefore, child.parentAnchorPosition);

            // SnapAnchorToClosestContact under a disabled top-level ArticulationBody throws NullReferenceException as in Unity.
            var disRootGo = new GameObject("DisabledOnlyRoot");
            SceneManager.MoveGameObjectToScene(disRootGo, localScene);
            var disRoot = disRootGo.AddComponent<ArticulationBody>();
            disRoot.enabled = false;
            var orphanGo = new GameObject("DisabledChild");
            orphanGo.transform.SetParent(disRootGo.transform, false);
            orphanGo.transform.localPosition = new Vector3(1f, 0f, 0f);
            orphanGo.AddComponent<BoxCollider>();
            var orphan = orphanGo.AddComponent<ArticulationBody>();
            Assert.Throws<NullReferenceException>(() => orphan.SnapAnchorToClosestContact());

            // GetJointForcesForAcceleration mismatch logs exact Unity diagnostic.
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                var res = child.GetJointForcesForAcceleration(new ArticulationReducedSpace(1f, 2f));
                Assert.Equal(0, res.dofCount);
            }
            finally { logger.logHandler = prev; }
            Assert.Single(capture.Entries);
            Assert.Contains("The DoFs of the provided acceleration should match those of the inbound joint", capture.Entries[0].Message);

            Object.DestroyImmediate(disRootGo);
            Object.DestroyImmediate(rootGo);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLoudStubsForInverseDynamicsAndUtilityMembers()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredInvDynArt");
            m_Objects.Add(go);
            var ab = go.AddComponent<ArticulationBody>();
            var buf = new List<float>();
            var jac = new ArticulationJacobian(1, 1);

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                string[] members =
                {
                    "UnityEngine.ArticulationBody.GetDenseJacobian",
                    "UnityEngine.ArticulationBody.GetJointGravityForces",
                    "UnityEngine.ArticulationBody.GetJointCoriolisCentrifugalForces",
                    "UnityEngine.ArticulationBody.GetJointExternalForces",
                    "UnityEngine.ArticulationBody.GetJointForcesForAcceleration",
                    "UnityEngine.ArticulationBody.GetClosestPoint",
                    "UnityEngine.ArticulationBody.PublishTransform",
                    "UnityEngine.ArticulationBody.SnapAnchorToClosestContact",
                };
                foreach (var m in members) Stubs.Forget(m);

                Assert.Equal(0, ab.GetDenseJacobian(ref jac));
                Assert.Equal(0, ab.GetJointGravityForces(buf));
                Assert.Equal(0, ab.GetJointCoriolisCentrifugalForces(buf));
                Assert.Equal(0, ab.GetJointExternalForces(buf, 0.02f));
                Assert.Equal(0, ab.GetJointForcesForAcceleration(new ArticulationReducedSpace(1f)).dofCount);
                Assert.Equal(Vector3.zero, ab.GetClosestPoint(Vector3.one));
                ab.PublishTransform();
                ab.SnapAnchorToClosestContact();

                foreach (var m in members)
                    Assert.Contains(capture.Entries, e => e.Message.Contains(m));
            }
            finally { logger.logHandler = prev; }
        }
    }
}
