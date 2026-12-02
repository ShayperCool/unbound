using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationDynamicsTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationDynamicsTests()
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

        ArticulationBody CreateBody(string name, Vector3 pos, Transform parent = null, Quaternion? rot = null)
        {
            var go = new GameObject(name);
            if (parent == null) m_Objects.Add(go);
            go.transform.SetParent(parent, false);
            go.transform.localPosition = pos;
            if (rot.HasValue) go.transform.localRotation = rot.Value;
            go.AddComponent<BoxCollider>();
            return go.AddComponent<ArticulationBody>();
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
        public void LocalPhysicsSceneFlushesMassAndSupportsDynamicsAndTeleport()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtDynLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var physicsScene = localScene.GetPhysicsScene();

            var rootGo = new GameObject("LocalArtRoot");
            SceneManager.MoveGameObjectToScene(rootGo, localScene);
            rootGo.transform.position = new Vector3(0f, 10f, 0f);
            rootGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
            rootGo.AddComponent<BoxCollider>();
            var root = rootGo.AddComponent<ArticulationBody>();
            root.useGravity = false;
            root.linearDamping = 0f;
            root.angularDamping = 0f;
            root.mass = 4f; // live mass dirty must flush before AddForce(Acceleration)

            root.AddForce(new Vector3(2f, 0f, 0f), ForceMode.Acceleration);
            Assert.Equal(new Vector3(8f, 0f, 0f), root.GetAccumulatedForce(0.02f));
            physicsScene.Simulate(0.02f);
            Assert.Equal(0.04f, root.linearVelocity.x, 3);
            Assert.Equal(Vector3.zero, root.GetAccumulatedForce(0.02f));

            root.Sleep();
            Assert.True(root.IsSleeping());
            root.TeleportRoot(new Vector3(5f, 12f, -3f), Quaternion.identity);
            Assert.False(root.IsSleeping());
            physicsScene.Simulate(0.02f);
            Assert.Equal(5f, root.transform.position.x, 3);
            Assert.Equal(12f, root.transform.position.y, 3);
            Assert.Equal(-3f, root.transform.position.z, 3);

            Object.DestroyImmediate(rootGo);
        }

        [Fact]
        public void SleepClearsTreeForcesZeroForceKeepsAsleepAndDiagnosticsMatch()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var root = CreateBody("DiagRoot", new Vector3(0f, 40f, 0f));
            root.useGravity = false;
            var child = CreateBody("DiagChild", Vector3.right * 2f, root.transform);
            child.useGravity = false;
            child.jointType = ArticulationJointType.RevoluteJoint;
            Physics.Simulate(0.02f);

            root.AddForce(new Vector3(10f, 0f, 0f), ForceMode.Force);
            child.AddForce(new Vector3(0f, 5f, 0f), ForceMode.Impulse);
            root.Sleep();
            Assert.True(root.IsSleeping());
            Assert.True(child.IsSleeping());
            Assert.Equal(Vector3.zero, root.GetAccumulatedForce(0.02f));
            Assert.Equal(Vector3.zero, child.GetAccumulatedForce(0.02f));

            // Zero force must not wake a sleeping articulation.
            root.AddForce(Vector3.zero, ForceMode.Impulse);
            Assert.True(root.IsSleeping());

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                Assert.Equal(Vector3.zero, root.GetAccumulatedForce(0f));
                Assert.Equal(Vector3.zero, root.GetAccumulatedTorque(0f));
                child.TeleportRoot(Vector3.one, Quaternion.identity);
                root.AddForceAtPosition(Vector3.right, Vector3.zero, ForceMode.Acceleration);
                root.AddForceAtPosition(Vector3.right, Vector3.zero, ForceMode.VelocityChange);
                root.AddForce(new Vector3(float.NaN, 0f, 0f));
                root.linearVelocity = new Vector3(1f, float.PositiveInfinity, 0f);
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "Delta time cannot be 0!");
            Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "Only the root body of this articulation can be teleported.");
            Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "Acceleration and Velocity Change aren't supported by the AddForceAtPosition function");
            Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "ArticulationBody.force assign attempt for 'DiagRoot' is not valid. Input force is { NaN, 0.000000, 0.000000 }.");
            Assert.Contains(capture.Entries, e => e.Type == LogType.Error && e.Message == "articulationBody.velocity assign attempt for 'DiagRoot' is not valid. Input velocity is { 1.000000, Infinity, 0.000000 }.");
        }

        [Fact]
        public void CombinedForceAndImpulseBothApplyInSameStepRegardlessOfOrder()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var body = CreateBody("ComboForceRoot", new Vector3(0f, 30f, 0f));
            body.useGravity = false;
            body.linearDamping = 0f;
            body.angularDamping = 0f;
            body.mass = 2f;
            Physics.Simulate(0.02f);

            // Force then Impulse (matches jointprojection articulation-dynamics force/combo-vel).
            body.AddForce(new Vector3(2f, 0f, 0f), ForceMode.Force);
            body.AddForce(new Vector3(0f, 1f, 0f), ForceMode.Impulse);
            Assert.Equal(new Vector3(2f, 50f, 0f), body.GetAccumulatedForce(0.02f));
            Physics.Simulate(0.02f);
            Assert.Equal(0.02f, body.linearVelocity.x, 3);
            Assert.Equal(0.5f, body.linearVelocity.y, 3);
            Assert.Equal(0f, body.linearVelocity.z, 3);

            // Impulse then Force + combined Torque Force & Impulse in the same step.
            body.linearVelocity = Vector3.zero;
            body.angularVelocity = Vector3.zero;
            body.AddForce(new Vector3(0f, 0f, 1f), ForceMode.Impulse);
            body.AddForce(new Vector3(4f, 0f, 0f), ForceMode.Force);
            body.AddTorque(new Vector3(2f, 0f, 0f), ForceMode.Force);
            body.AddTorque(new Vector3(0f, 1f, 0f), ForceMode.Impulse);
            Assert.Equal(new Vector3(2f, 50f, 0f), body.GetAccumulatedTorque(0.02f));
            Physics.Simulate(0.02f);
            Assert.Equal(0.04f, body.linearVelocity.x, 3);
            Assert.Equal(0f, body.linearVelocity.y, 3);
            Assert.Equal(0.5f, body.linearVelocity.z, 3);
            Assert.True(body.angularVelocity.x > 0.01f, $"Expected positive angularVelocity.x, got {body.angularVelocity}");
            Assert.True(body.angularVelocity.y > 0.1f, $"Expected positive angularVelocity.y, got {body.angularVelocity}");

            // Defensive edge cases: PositiveInfinity and NaN limits survive sibling rebuild without sentinel collision;
            // non-finite TeleportRoot does not crash.
            body.maxLinearVelocity = float.PositiveInfinity;
            CreateBody("SiblingChild", Vector3.right * 2f, body.transform);
            Assert.True(float.IsPositiveInfinity(body.maxLinearVelocity));

            body.maxLinearVelocity = float.NaN;
            CreateBody("SiblingChild2", Vector3.left * 2f, body.transform);
            Assert.True(float.IsNaN(body.maxLinearVelocity));

            body.TeleportRoot(new Vector3(float.NaN, 0f, 0f), Quaternion.identity);
            body.TeleportRoot(Vector3.zero, new Quaternion(float.NaN, 0f, 0f, 1f));
        }

        [Fact]
        public void LivePhysicsGlobalsAndMassChangeAccumulatedForceCancellation()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            float savedSleep = Physics.sleepThreshold;
            float savedMaxDep = Physics.defaultMaxDepenetrationVelocity;
            float savedMaxAng = Physics.defaultMaxAngularSpeed;
            try
            {
                // Ensure world is already initialized before modifying live globals.
                Physics.Simulate(0.02f);
                Physics.sleepThreshold = 0.25f;
                Physics.defaultMaxDepenetrationVelocity = 4f;
                Physics.defaultMaxAngularSpeed = 12f;

                var body = CreateBody("LiveGlobalsRoot", new Vector3(0f, 50f, 0f));
                body.useGravity = false;
                body.linearDamping = 0f;
                body.angularDamping = 0f;
                Assert.Equal(0.25f, body.sleepThreshold, 4);
                Assert.Equal(4f, body.maxDepenetrationVelocity, 4);
                Assert.Equal(12f, body.maxAngularVelocity, 4);
                Assert.Equal(100f, body.maxLinearVelocity, 4);

                // Sibling rebuild picks up live Physics.sleepThreshold.
                body.sleepThreshold = 0.75f;
                CreateBody("LiveGlobalsChild", Vector3.right * 2f, body.transform);
                Assert.Equal(0.25f, body.sleepThreshold, 4);

                // Mass change after AddForce rescales GetAccumulatedForce from PhysX VelocityMod so -acc cancels motion.
                body.mass = 2f;
                Physics.Simulate(0.02f);
                body.AddForce(new Vector3(4f, 0f, 0f), ForceMode.Force);
                body.mass = 10f;
                var acc = body.GetAccumulatedForce(0.02f);
                Assert.Equal(20f, acc.x, 3);
                Assert.Equal(0f, acc.y, 3);
                Assert.Equal(0f, acc.z, 3);
                body.AddForce(-acc, ForceMode.Force);
                Physics.Simulate(0.02f);
                Assert.Equal(0f, body.linearVelocity.x, 3);
            }
            finally
            {
                Physics.sleepThreshold = savedSleep;
                Physics.defaultMaxDepenetrationVelocity = savedMaxDep;
                Physics.defaultMaxAngularSpeed = savedMaxAng;
            }
        }

        [Fact]
        public void TreeSettingsFlushBeforeRootSleepAndDirectAccelerationModesAvoidRoundTripDrift()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            // Tree-wide settings flush: pending child drive update flushes before root.Sleep(), so the tree stays asleep across Simulate().
            var root = CreateBody("TreeFlushRoot", new Vector3(0f, 60f, 0f));
            root.useGravity = false;
            var child = CreateBody("TreeFlushChild", Vector3.right * 2f, root.transform);
            child.useGravity = false;
            child.jointType = ArticulationJointType.RevoluteJoint;
            Physics.Simulate(0.02f);

            child.SetDriveTarget(ArticulationDriveAxis.X, 45f);
            root.Sleep();
            Assert.True(root.IsSleeping());
            Physics.Simulate(0.02f);
            Assert.True(root.IsSleeping());

            // Direct PxForceMode::eACCELERATION on anisotropic rotated rod avoids I * I^-1 cross-axis drift.
            var rodGo = new GameObject("AnisotropicRod");
            m_Objects.Add(rodGo);
            rodGo.transform.position = new Vector3(10f, 60f, 0f);
            rodGo.transform.rotation = Quaternion.Euler(45f, 0f, 0f);
            var box = rodGo.AddComponent<BoxCollider>();
            box.size = new Vector3(0.1f, 0.1f, 2f);
            var rod = rodGo.AddComponent<ArticulationBody>();
            rod.useGravity = false;
            rod.linearDamping = 0f;
            rod.angularDamping = 0f;
            rod.mass = 1f;
            Physics.Simulate(0.02f);

            // Direct PxForceMode::eACCELERATION and eVELOCITY_CHANGE on anisotropic rotated rod avoid I * I^-1 drift.
            rod.AddTorque(new Vector3(0f, 1f, 0f), ForceMode.Acceleration);
            Physics.Simulate(0.02f);
            Assert.Equal(0f, rod.angularVelocity.x, 4);
            Assert.Equal(0.02f, rod.angularVelocity.y, 4);
            Assert.Equal(0f, rod.angularVelocity.z, 4);

            rod.angularVelocity = Vector3.zero;
            rod.AddTorque(new Vector3(0f, 0.5f, 0f), ForceMode.VelocityChange);
            Physics.Simulate(0.02f);
            Assert.Equal(0f, rod.angularVelocity.x, 4);
            Assert.Equal(0.5f, rod.angularVelocity.y, 4);
            Assert.Equal(0f, rod.angularVelocity.z, 4);

            // Direct Acceleration/VelocityChange remain exact across extreme link masses.
            rod.linearVelocity = Vector3.zero;
            rod.mass = 1e-6f;
            rod.AddForce(new Vector3(1f, 0f, 0f), ForceMode.Acceleration);
            rod.AddForce(new Vector3(0f, 2f, 0f), ForceMode.VelocityChange);
            Physics.Simulate(0.02f);
            Assert.Equal(0.02f, rod.linearVelocity.x, 5);
            Assert.Equal(2f, rod.linearVelocity.y, 5);
        }

        [Fact]
        public void CrossSceneReparentMigratesBeforeArticulationFlush()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtCrossScene", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);

            var root = CreateBody("CrossRoot", new Vector3(0f, 30f, 0f));
            root.useGravity = false;
            var sibling = CreateBody("CrossSibling", Vector3.right * 2f, root.transform);
            sibling.useGravity = false;
            sibling.jointType = ArticulationJointType.RevoluteJoint;

            var childGo = new GameObject("CrossChild");
            SceneManager.MoveGameObjectToScene(childGo, localScene);
            childGo.transform.position = new Vector3(0f, 30f, 2f);
            childGo.AddComponent<BoxCollider>();
            var child = childGo.AddComponent<ArticulationBody>();
            child.useGravity = false;
            child.jointType = ArticulationJointType.RevoluteJoint;

            // Reparent child across physics scenes into root's hierarchy, then write sibling.jointPosition + root.TeleportRoot.
            childGo.transform.SetParent(root.transform, false);
            sibling.jointPosition = new ArticulationReducedSpace(0.5f);
            root.TeleportRoot(new Vector3(60f, 35f, -5f), Quaternion.identity);
            Physics.Simulate(0.02f);

            Assert.Equal(0.5f, sibling.jointPosition[0], 2);
            Assert.Equal(60f, root.transform.position.x, 2);
            Assert.Equal(35f, root.transform.position.y, 2);
            Assert.Equal(-5f, root.transform.position.z, 2);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLoudStubs()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var body = CreateBody("UnmeasuredArt", Vector3.zero);
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                Stubs.Forget("UnityEngine.ArticulationBody.AddForce");
                Stubs.Forget("UnityEngine.ArticulationBody.AddTorque");
                Stubs.Forget("UnityEngine.ArticulationBody.AddForceAtPosition");
                Stubs.Forget("UnityEngine.ArticulationBody.linearVelocity");
                Stubs.Forget("UnityEngine.ArticulationBody.angularVelocity");
                Stubs.Forget("UnityEngine.ArticulationBody.TeleportRoot");
                Stubs.Forget("UnityEngine.ArticulationBody.Sleep");
                Stubs.Forget("UnityEngine.ArticulationBody.IsSleeping");
                Stubs.Forget("UnityEngine.ArticulationBody.WakeUp");
                Stubs.Forget("UnityEngine.ArticulationBody.maxLinearVelocity");
                Stubs.Forget("UnityEngine.ArticulationBody.sleepThreshold");
                Stubs.Forget("UnityEngine.ArticulationBody.GetPointVelocity");
                Stubs.Forget("UnityEngine.ArticulationBody.GetAccumulatedForce");

                body.AddForce(Vector3.right);
                body.AddTorque(Vector3.up);
                body.AddForceAtPosition(Vector3.right, Vector3.zero);
                body.linearVelocity = Vector3.one;
                body.angularVelocity = Vector3.one;
                body.TeleportRoot(Vector3.one, Quaternion.identity);
                body.Sleep();
                Assert.False(body.IsSleeping());
                body.WakeUp();
                Assert.Equal(0f, body.maxLinearVelocity);
                Assert.Equal(0f, body.sleepThreshold);
                Assert.Equal(Vector3.zero, body.GetPointVelocity(Vector3.one));
                Assert.Equal(Vector3.zero, body.GetAccumulatedForce());
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.AddForce"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.TeleportRoot"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.maxLinearVelocity"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.GetAccumulatedForce"));
        }
    }
}
