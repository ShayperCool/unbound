using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationMassTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationMassTests()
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
        public void SerializedCustomMassPropertiesLoadWithoutUnsupportedWarning()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            const string yaml = @"ArticulationBody:
  m_Mass: 5
  m_CenterOfMass: {x: 0.5, y: 1.25, z: -0.75}
  m_InertiaTensor: {x: 2, y: 4, z: 8}
  m_InertiaRotation: {x: 0, y: 0.70710677, z: 0, w: 0.70710677}
  m_ImplicitCom: 0
  m_ImplicitTensor: 0
  m_UseGravity: 0
";
            var bodyNode = TestYaml.DocumentBody(yaml);

            var go = new GameObject("SerializedMassArt");
            m_Objects.Add(go);
            go.SetActive(false);
            go.transform.position = new Vector3(10f, 20f, 30f);
            go.AddComponent<BoxCollider>();
            var ab = go.AddComponent<ArticulationBody>();
            ab.ReadSerialized(bodyNode, null);

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                go.SetActive(true);
                Assert.False(ab.automaticCenterOfMass);
                Assert.False(ab.automaticInertiaTensor);
                Assert.Equal(5f, ab.mass, 4);
                Assert.Equal(new Vector3(0.5f, 1.25f, -0.75f), ab.centerOfMass);
                Assert.Equal(new Vector3(10.5f, 21.25f, 29.25f), ab.worldCenterOfMass);
                Assert.Equal(new Vector3(2f, 4f, 8f), ab.inertiaTensor);
                Assert.Equal(0.7071f, ab.inertiaTensorRotation.y, 3);
                Assert.Equal(0.7071f, ab.inertiaTensorRotation.w, 3);
            }
            finally { logger.logHandler = prev; }

            Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("ArticulationBody"));
        }

        [Fact]
        public void WorldInertiaTensorMatrixAndExplicitMassUpdateInLocalPhysicsScene()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtMassLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var physicsScene = localScene.GetPhysicsScene();

            var go = new GameObject("LocalMassArt");
            SceneManager.MoveGameObjectToScene(go, localScene);
            go.transform.position = new Vector3(0f, 10f, 0f);
            go.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
            go.AddComponent<BoxCollider>();
            var ab = go.AddComponent<ArticulationBody>();
            ab.useGravity = false;
            ab.linearDamping = 0f;
            ab.angularDamping = 0f;
            ab.mass = 2f;
            ab.centerOfMass = new Vector3(1f, 0f, 0f);
            ab.inertiaTensor = new Vector3(10f, 2f, 4f);
            ab.inertiaTensorRotation = Quaternion.identity;

            // Rotated 90 deg around Z: world X aligns with local -Y (I=2), world Y aligns with local +X (I=10), world Z = local Z (I=4).
            var m = ab.worldInertiaTensorMatrix;
            Assert.Equal(2f, m.m00, 3);
            Assert.Equal(10f, m.m11, 3);
            Assert.Equal(4f, m.m22, 3);
            Assert.Equal(1f, m.m33, 4);
            Assert.Equal(0f, m.m01, 3);

            // Toggling both auto flags off after computing auto inertia and then changing mass preserves inertia while updating mass.
            ab.ResetInertiaTensor();
            ab.ResetCenterOfMass();
            var autoInertia = ab.inertiaTensor;
            ab.automaticCenterOfMass = false;
            ab.automaticInertiaTensor = false;
            var frozenInertia = ab.inertiaTensor;
            ab.mass = 10f;
            ab.AddForce(new Vector3(10f, 0f, 0f), ForceMode.Impulse);
            physicsScene.Simulate(0.02f);
            Assert.Equal(1f, ab.linearVelocity.x, 3);
            Assert.Equal(frozenInertia.x, ab.inertiaTensor.x, 3);
            Assert.Equal(frozenInertia.y, ab.inertiaTensor.y, 3);
            Assert.Equal(frozenInertia.z, ab.inertiaTensor.z, 3);
            Assert.NotEqual(autoInertia.y, frozenInertia.y);

            Object.DestroyImmediate(go);
        }

        [Fact]
        public void DeferredMassColliderAndActivationFlushBeforeMassPropertySetters()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;

            // 1. Pending mass update under automaticInertiaTensor==true must rescale inertia before freezing.
            var go1 = new GameObject("DeferredMassFreeze");
            m_Objects.Add(go1);
            var box1 = go1.AddComponent<BoxCollider>();
            box1.size = new Vector3(2f, 2f, 2f);
            box1.center = new Vector3(1f, 0f, 0f);
            var ab1 = go1.AddComponent<ArticulationBody>();
            ab1.mass = 6f;
            ab1.centerOfMass = new Vector3(3f, 0f, 0f);
            ab1.mass = 12f;
            ab1.automaticInertiaTensor = false;
            var inertia1 = ab1.inertiaTensor;
            Assert.Equal(8f, inertia1.x, 3);
            Assert.Equal(56f, inertia1.y, 3);
            Assert.Equal(56f, inertia1.z, 3);

            // 2. Pending collider recenter under automaticCenterOfMass==true must update CoM before freezing.
            var go2 = new GameObject("DeferredColliderFreeze");
            m_Objects.Add(go2);
            var box2 = go2.AddComponent<BoxCollider>();
            box2.size = new Vector3(2f, 2f, 2f);
            box2.center = new Vector3(1f, 0f, 0f);
            var ab2 = go2.AddComponent<ArticulationBody>();
            ab2.inertiaTensor = new Vector3(3f, 4f, 5f);
            box2.center = new Vector3(5f, 0f, 0f);
            ab2.automaticCenterOfMass = false;
            Assert.Equal(new Vector3(5f, 0f, 0f), ab2.centerOfMass);

            // 3. Immediate inertiaTensor.set after SetActive(true) flushes initial automatic inertia first,
            //    preserving identity rotation when automaticCenterOfMass==false (matches mode/tensor-flip-explicit-com-rot).
            var go3 = new GameObject("DeferredActivateTensorFlip");
            m_Objects.Add(go3);
            go3.SetActive(false);
            go3.AddComponent<BoxCollider>();
            var ab3 = go3.AddComponent<ArticulationBody>();
            ab3.centerOfMass = new Vector3(0.5f, 0f, 0f);
            ab3.inertiaTensorRotation = Quaternion.Euler(0f, 30f, 0f);
            ab3.automaticInertiaTensor = true;
            go3.SetActive(true);
            ab3.inertiaTensor = new Vector3(6f, 7f, 8f);
            Assert.Equal(Quaternion.identity, ab3.inertiaTensorRotation);
            var inertia3 = ab3.inertiaTensor;
            Assert.Equal(6f, inertia3.x, 4);
            Assert.Equal(7f, inertia3.y, 4);
            Assert.Equal(8f, inertia3.z, 4);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLoudStubsForMassProperties()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredMassArt");
            m_Objects.Add(go);
            var ab = go.AddComponent<ArticulationBody>();

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                Stubs.Forget("UnityEngine.ArticulationBody.automaticCenterOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.automaticInertiaTensor");
                Stubs.Forget("UnityEngine.ArticulationBody.centerOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.worldCenterOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.inertiaTensor");
                Stubs.Forget("UnityEngine.ArticulationBody.inertiaTensorRotation");
                Stubs.Forget("UnityEngine.ArticulationBody.worldInertiaTensorMatrix");
                Stubs.Forget("UnityEngine.ArticulationBody.ResetCenterOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.ResetInertiaTensor");

                Assert.False(ab.automaticCenterOfMass);
                Assert.False(ab.automaticInertiaTensor);
                Assert.Equal(Vector3.zero, ab.centerOfMass);
                Assert.Equal(Vector3.zero, ab.worldCenterOfMass);
                Assert.Equal(Vector3.zero, ab.inertiaTensor);
                Assert.Equal(default(Quaternion), ab.inertiaTensorRotation);
                Assert.Equal(default(Matrix4x4), ab.worldInertiaTensorMatrix);
                ab.ResetCenterOfMass();
                ab.ResetInertiaTensor();
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.automaticCenterOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.automaticInertiaTensor"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.centerOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.worldCenterOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.inertiaTensor"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.inertiaTensorRotation"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.worldInertiaTensorMatrix"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.ResetCenterOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.ResetInertiaTensor"));

            // Also verify all 5 property setters remain guarded by Compat.ArticulationPhysicsMeasured.
            capture.Entries.Clear();
            logger.logHandler = capture;
            try
            {
                Stubs.Forget("UnityEngine.ArticulationBody.automaticCenterOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.automaticInertiaTensor");
                Stubs.Forget("UnityEngine.ArticulationBody.centerOfMass");
                Stubs.Forget("UnityEngine.ArticulationBody.inertiaTensor");
                Stubs.Forget("UnityEngine.ArticulationBody.inertiaTensorRotation");

                ab.automaticCenterOfMass = false;
                ab.automaticInertiaTensor = false;
                ab.centerOfMass = Vector3.one;
                ab.inertiaTensor = Vector3.one;
                ab.inertiaTensorRotation = Quaternion.identity;
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.automaticCenterOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.automaticInertiaTensor"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.centerOfMass"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.inertiaTensor"));
            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.inertiaTensorRotation"));
        }
    }
}
