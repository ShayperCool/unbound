using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationLayersCcdTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationLayersCcdTests()
        {
            m_SavedSimMode = Physics.simulationMode;
            m_SavedGravity = Physics.gravity;
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = Vector3.zero;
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

        static YNode YScalar(string s) => new YNode { Kind = YKind.Scalar, Scalar = s };

        static YNode YMap(params (string Key, YNode Value)[] entries)
        {
            var keys = new string[entries.Length];
            var values = new YNode[entries.Length];
            for (int i = 0; i < entries.Length; i++)
            {
                keys[i] = entries[i].Key;
                values[i] = entries[i].Value;
            }
            return new YNode { Kind = YKind.Map, Keys = keys, Values = values };
        }

        [Fact]
        public void LocalPhysicsLayerOverridesCcdAndSerializationWork()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtLayersCcdLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var physicsScene = localScene.GetPhysicsScene();

            // 1. ReadSerialized loads m_IncludeLayers, m_ExcludeLayers, m_CollisionDetectionMode without reporting unsupported.
            var yaml = YMap(
                ("m_Mass", YScalar("2")),
                ("m_IncludeLayers", YMap(("m_Bits", YScalar((1 << 9).ToString())))),
                ("m_ExcludeLayers", YMap(("m_Bits", YScalar((1 << 10).ToString())))),
                ("m_CollisionDetectionMode", YScalar(((int)CollisionDetectionMode.ContinuousSpeculative).ToString())));
            var serGo = new GameObject("SerArt");
            SceneManager.MoveGameObjectToScene(serGo, localScene);
            var serAb = serGo.AddComponent<ArticulationBody>();
            serAb.ReadSerialized(yaml, null);
            Assert.Equal(1 << 9, serAb.includeLayers.value);
            Assert.Equal(1 << 10, serAb.excludeLayers.value);
            Assert.Equal(CollisionDetectionMode.ContinuousSpeculative, serAb.collisionDetectionMode);
            Assert.Null(serAb.UnsupportedSettings);

            // 2. Local physics scene: excludeLayers prevents collision with thin wall; Continuous CCD prevents tunneling.
            var wallGo = new GameObject("LocalCcdWall");
            SceneManager.MoveGameObjectToScene(wallGo, localScene);
            wallGo.layer = 8;
            wallGo.transform.position = new Vector3(0f, 0f, 0f);
            wallGo.AddComponent<BoxCollider>().size = new Vector3(0.05f, 10f, 10f);

            var ballGo = new GameObject("LocalCcdBall");
            SceneManager.MoveGameObjectToScene(ballGo, localScene);
            ballGo.layer = 8;
            ballGo.transform.position = new Vector3(-0.6f, 0f, 0f);
            ballGo.AddComponent<SphereCollider>().radius = 0.15f;
            var ballAb = ballGo.AddComponent<ArticulationBody>();
            ballAb.useGravity = false;
            ballAb.linearDamping = 0f;
            ballAb.maxLinearVelocity = 200f;
            ballAb.collisionDetectionMode = CollisionDetectionMode.Continuous;

            // Control A: with layer 8 excluded, even Continuous CCD passes right through the wall.
            ballAb.excludeLayers = 1 << 8;
            physicsScene.Simulate(0.02f);
            ballAb.linearVelocity = new Vector3(60f, 0f, 0f);
            for (int i = 0; i < 3; i++) physicsScene.Simulate(0.02f);
            Assert.True(ballGo.transform.position.x > 0.5f, $"Expected tunnel when excluded, got x={ballGo.transform.position.x}");

            // Control B: clear excludeLayers (live refilter), reset pose, launch again -> Continuous CCD stops before wall.
            ballAb.excludeLayers = 0;
            ballAb.TeleportRoot(new Vector3(-0.6f, 0f, 0f), Quaternion.identity);
            ballAb.linearVelocity = new Vector3(60f, 0f, 0f);
            for (int i = 0; i < 3; i++) physicsScene.Simulate(0.02f);
            Assert.True(ballGo.transform.position.x < 0f, $"Expected CCD hit when unexcluded, got x={ballGo.transform.position.x}");

            // Control C: Physics.ReadSettings immediately syncs gravity to existing local physics world.
            var gravNode = YMap(
                ("m_Gravity", YMap(
                    ("x", YScalar("0")),
                    ("y", YScalar("-15")),
                    ("z", YScalar("0")))));
            Physics.ReadSettings(gravNode);
            var childGo = new GameObject("LocalGravChild");
            childGo.transform.SetParent(serGo.transform, false);
            childGo.transform.localPosition = new Vector3(0f, 0f, 1f);
            serAb.immovable = true;
            var childAb = childGo.AddComponent<ArticulationBody>();
            childAb.jointType = ArticulationJointType.RevoluteJoint;
            childAb.anchorRotation = Quaternion.identity;
            childAb.mass = 2f;
            childAb.centerOfMass = new Vector3(0f, 0f, 1f);
            var grav = new List<float>();
            Assert.Equal(1, serAb.GetJointGravityForces(grav));
            Assert.Equal(30f, Mathf.Abs(grav[0]), 1);

            Object.DestroyImmediate(ballGo);
            Object.DestroyImmediate(wallGo);
            Object.DestroyImmediate(serGo);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLoudStubsForLayerOverridesAndCcd()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredLayerCcdArt");
            m_Objects.Add(go);
            var ab = go.AddComponent<ArticulationBody>();

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                string[] members =
                {
                    "UnityEngine.ArticulationBody.includeLayers",
                    "UnityEngine.ArticulationBody.excludeLayers",
                    "UnityEngine.ArticulationBody.collisionDetectionMode",
                };
                foreach (var m in members) Stubs.Forget(m);

                Assert.Equal(0, ab.includeLayers.value);
                Assert.Equal(0, ab.excludeLayers.value);
                Assert.Equal(CollisionDetectionMode.Discrete, ab.collisionDetectionMode);
                ab.includeLayers = 1 << 8;
                ab.excludeLayers = 1 << 9;
                ab.collisionDetectionMode = CollisionDetectionMode.Continuous;

                foreach (var m in members)
                    Assert.Contains(capture.Entries, e => e.Message.Contains(m));

                // Unmeasured release still flags non-zero serialized settings as unsupported (each field independently).
                ab.ReadSerialized(YMap(("m_CollisionDetectionMode", YScalar("1"))), null);
                Assert.NotNull(ab.UnsupportedSettings);

                var abInc = new GameObject("UnmeasuredInc").AddComponent<ArticulationBody>();
                abInc.ReadSerialized(YMap(("m_IncludeLayers", YMap(("m_Bits", YScalar("256"))))), null);
                Assert.NotNull(abInc.UnsupportedSettings);

                var abExc = new GameObject("UnmeasuredExc").AddComponent<ArticulationBody>();
                abExc.ReadSerialized(YMap(("m_ExcludeLayers", YMap(("m_Bits", YScalar("512"))))), null);
                Assert.NotNull(abExc.UnsupportedSettings);
            }
            finally { logger.logHandler = prev; }
        }
    }
}
