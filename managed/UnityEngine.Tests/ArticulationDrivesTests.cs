using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class ArticulationDrivesTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            m_Objects.Clear();
        }

        ArticulationBody MakeBody(string name, Transform parent = null)
        {
            var go = new GameObject(name);
            if (parent != null) go.transform.SetParent(parent, false);
            m_Objects.Add(go);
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
        public void DefaultDrivesValidationClampingAndReducedSpaceIndexer()
        {
            var body = MakeBody("ArtDriveBody");
            Assert.Equal(float.MaxValue, body.xDrive.forceLimit);
            Assert.Equal(float.MaxValue, body.yDrive.forceLimit);
            Assert.Equal(float.MaxValue, body.zDrive.forceLimit);
            Assert.Equal(0f, body.xDrive.lowerLimit);
            Assert.Equal(0f, body.xDrive.upperLimit);
            Assert.Equal(ArticulationDriveType.Force, body.xDrive.driveType);

            // Clamps lowerLimit to upperLimit when lower > upper
            body.xDrive = new ArticulationDrive
            {
                lowerLimit = 45f,
                upperLimit = 15f,
                stiffness = 30f,
                damping = 4f,
                forceLimit = 100f,
                target = 10f,
                targetVelocity = 2f,
                driveType = ArticulationDriveType.Acceleration,
            };
            Assert.Equal(15f, body.xDrive.lowerLimit);
            Assert.Equal(15f, body.xDrive.upperLimit);
            Assert.Equal(ArticulationDriveType.Acceleration, body.xDrive.driveType);

            // Non-finite properties log error and leave drive unchanged
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                var bad = body.xDrive;
                bad.stiffness = float.NaN;
                body.xDrive = bad;
                body.SetDriveTarget(ArticulationDriveAxis.X, float.PositiveInfinity);
                body.SetDriveTargetVelocity(ArticulationDriveAxis.Y, float.NegativeInfinity);
                body.SetDriveLimits(ArticulationDriveAxis.Z, float.NaN, 10f);
                body.SetDriveStiffness(ArticulationDriveAxis.X, float.NaN);
                body.SetDriveDamping(ArticulationDriveAxis.X, float.PositiveInfinity);
                body.SetDriveForceLimit(ArticulationDriveAxis.X, float.NegativeInfinity);
            }
            finally { logger.logHandler = prev; }

            Assert.Equal(6, capture.Entries.Count);
            Assert.Equal(LogType.Error, capture.Entries[0].Type);
            Assert.Equal("The supplied joint drive has non-finite values. The drive was not set.", capture.Entries[0].Message);
            for (int i = 1; i < capture.Entries.Count; i++)
            {
                Assert.Equal(LogType.Error, capture.Entries[i].Type);
                Assert.Equal("Supplied Articulation Body Drive property is not finite. The drive property was not set.", capture.Entries[i].Message);
            }
            Assert.Equal(30f, body.xDrive.stiffness);
            Assert.Equal(10f, body.xDrive.target);
            Assert.Equal(0f, body.zDrive.lowerLimit);
            Assert.Equal(0f, body.zDrive.upperLimit);

            // All SetDrive* mutators ignore absolute deltas below 1e-6 and apply >= 1e-6
            body.SetDriveLimits(ArticulationDriveAxis.Y, 0f, 5e-7f);
            Assert.Equal(0f, body.yDrive.lowerLimit);
            Assert.Equal(0f, body.yDrive.upperLimit);
            body.SetDriveLimits(ArticulationDriveAxis.Y, 0f, 2e-6f);
            Assert.Equal(2e-6f, body.yDrive.upperLimit);
            body.SetDriveLimits(ArticulationDriveAxis.Y, 100f, 100f);
            body.SetDriveLimits(ArticulationDriveAxis.Y, 100f, 100.00005f);
            Assert.Equal(100.00005f, body.yDrive.upperLimit);
            body.SetDriveTarget(ArticulationDriveAxis.Y, 5e-7f);
            body.SetDriveTargetVelocity(ArticulationDriveAxis.Y, 5e-7f);
            body.SetDriveStiffness(ArticulationDriveAxis.Y, 5e-7f);
            body.SetDriveDamping(ArticulationDriveAxis.Y, 5e-7f);
            body.SetDriveForceLimit(ArticulationDriveAxis.Y, 0f);
            body.SetDriveForceLimit(ArticulationDriveAxis.Y, 5e-7f);
            Assert.Equal(0f, body.yDrive.target);
            Assert.Equal(0f, body.yDrive.targetVelocity);
            Assert.Equal(0f, body.yDrive.stiffness);
            Assert.Equal(0f, body.yDrive.damping);
            Assert.Equal(0f, body.yDrive.forceLimit);

            // SetDrive* helpers update matching axis and ignore invalid enum axis safely
            body.SetDriveTarget(ArticulationDriveAxis.Y, 22f);
            body.SetDriveTargetVelocity(ArticulationDriveAxis.Y, -3f);
            body.SetDriveLimits(ArticulationDriveAxis.Y, 12f, -4f);
            body.SetDriveStiffness(ArticulationDriveAxis.Y, 80f);
            body.SetDriveDamping(ArticulationDriveAxis.Y, 9f);
            body.SetDriveForceLimit(ArticulationDriveAxis.Y, 40f);
            body.SetDriveTarget((ArticulationDriveAxis)99, 123f);

            Assert.Equal(22f, body.yDrive.target);
            Assert.Equal(-3f, body.yDrive.targetVelocity);
            Assert.Equal(-4f, body.yDrive.lowerLimit);
            Assert.Equal(-4f, body.yDrive.upperLimit);
            Assert.Equal(80f, body.yDrive.stiffness);
            Assert.Equal(9f, body.yDrive.damping);
            Assert.Equal(40f, body.yDrive.forceLimit);

            // ArticulationReducedSpace constructors & bounds checks
            var s1 = new ArticulationReducedSpace(1.5f);
            Assert.Equal(1, s1.dofCount);
            Assert.Equal(1.5f, s1[0]);
            Assert.Throws<IndexOutOfRangeException>(() => s1[-1]);
            Assert.Throws<IndexOutOfRangeException>(() => s1[1]);

            var s3 = new ArticulationReducedSpace(1f, 2f, 3f);
            Assert.Equal(3, s3.dofCount);
            s3[2] = 9f;
            Assert.Equal(9f, s3[2]);
            Assert.Throws<IndexOutOfRangeException>(() => s3[3] = 0f);
            s3.dofCount = 5;
            Assert.Throws<IndexOutOfRangeException>(() => s3[3]);
            Assert.Throws<IndexOutOfRangeException>(() => s3[4] = 1f);
        }

        [Fact]
        public void CopyFromAndSerializationPreserveDrivesAndClearUnsupportedDriveGuard()
        {
            var root = MakeBody("Root");
            root.immovable = true;
            var child = MakeBody("Child", root.transform);
            child.jointType = ArticulationJointType.RevoluteJoint;
            child.twistLock = ArticulationDofLock.LimitedMotion;
            child.xDrive = new ArticulationDrive
            {
                lowerLimit = -20f,
                upperLimit = 40f,
                stiffness = 75f,
                damping = 5f,
                forceLimit = 150f,
                target = 15f,
                targetVelocity = 1f,
                driveType = ArticulationDriveType.Target,
            };
            child.maxJointVelocity = 12f;
            Assert.Null(child.UnsupportedSettings);

            var cloneGo = Object.Instantiate(root.gameObject);
            m_Objects.Add(cloneGo);
            var cloneChild = cloneGo.transform.GetChild(0).GetComponent<ArticulationBody>();
            Assert.Equal(-20f, cloneChild.xDrive.lowerLimit);
            Assert.Equal(40f, cloneChild.xDrive.upperLimit);
            Assert.Equal(75f, cloneChild.xDrive.stiffness);
            Assert.Equal(5f, cloneChild.xDrive.damping);
            Assert.Equal(150f, cloneChild.xDrive.forceLimit);
            Assert.Equal(15f, cloneChild.xDrive.target);
            Assert.Equal(1f, cloneChild.xDrive.targetVelocity);
            Assert.Equal(ArticulationDriveType.Target, cloneChild.xDrive.driveType);
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? 12f : 0f, cloneChild.maxJointVelocity);
            Assert.Null(cloneChild.UnsupportedSettings);

            // Deserializing drives preserves fields, clamps inverted limits, and keeps UnsupportedSettings clear
            var body = TestYaml.DocumentBody(
@"ArticulationBody:
  m_ArticulationJointType: 2
  m_Twist: 1
  m_XDrive:
    lowerLimit: 35
    upperLimit: 10
    stiffness: 60
    damping: 3.5
    forceLimit: 90
    target: 8
    targetVelocity: -2
    driveType: 1
  m_YDrive:
    lowerLimit: -5
    upperLimit: 15
    stiffness: 20
    damping: 1
    target: 4
    targetVelocity: 0.5
    driveType: 3
");
            var loaded = MakeBody("Loaded");
            loaded.ReadSerialized(body, null);
            Assert.Equal(10f, loaded.xDrive.lowerLimit);
            Assert.Equal(10f, loaded.xDrive.upperLimit);
            Assert.Equal(60f, loaded.xDrive.stiffness);
            Assert.Equal(3.5f, loaded.xDrive.damping);
            Assert.Equal(90f, loaded.xDrive.forceLimit);
            Assert.Equal(8f, loaded.xDrive.target);
            Assert.Equal(-2f, loaded.xDrive.targetVelocity);
            Assert.Equal(ArticulationDriveType.Acceleration, loaded.xDrive.driveType);
            Assert.Equal(float.MaxValue, loaded.yDrive.forceLimit);
            Assert.Equal(ArticulationDriveType.Velocity, loaded.yDrive.driveType);
            Assert.Equal(float.MaxValue, loaded.zDrive.forceLimit);
            Assert.Null(loaded.UnsupportedSettings);
        }

        [Fact]
        public void LiveMaxJointVelocityFlushesImmediatelyAndPreservesNegativeValuesAcrossRebuilds()
        {
            var root = MakeBody("LiveRoot");
            root.immovable = true;
            var child = MakeBody("LiveChild", root.transform);
            child.jointType = ArticulationJointType.RevoluteJoint;
            child.useGravity = false;

            // Inactive child reads 0 before activation and 100 once active on measured release
            var inactGo = new GameObject("InactiveChild");
            inactGo.SetActive(false);
            inactGo.transform.SetParent(root.transform, false);
            m_Objects.Add(inactGo);
            var inactChild = inactGo.AddComponent<ArticulationBody>();
            inactChild.jointType = ArticulationJointType.RevoluteJoint;
            Assert.Equal(0f, inactChild.maxJointVelocity);
            inactGo.SetActive(true);
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? 100f : 0f, inactChild.maxJointVelocity);

            // Live read-after-write without an intervening Simulate returns the written value immediately
            Physics.Simulate(0.02f);
            child.maxJointVelocity = 5f;
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? 5f : 0f, child.maxJointVelocity);
            child.maxJointVelocity = -5f;
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? -5f : 0f, child.maxJointVelocity);
            Physics.Simulate(0.02f);
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? -5f : 0f, child.maxJointVelocity);

            // Adding a sibling rebuilds the native articulation tree and must preserve -5f
            var sib = MakeBody("LiveSib", root.transform);
            sib.jointType = ArticulationJointType.RevoluteJoint;
            Assert.Equal(Compat.ArticulationPhysicsMeasured ? -5f : 0f, child.maxJointVelocity);

            // Live anchor edit followed immediately by jointPosition flushes joint frames before applying cache
            child.anchorPosition = new Vector3(-1f, 0f, 0f);
            child.jointPosition = new ArticulationReducedSpace(0.4f);
            if (Compat.ArticulationPhysicsMeasured)
            {
                Assert.False(child.m_SimulationSettingsDirty);
                Assert.Equal(1, child.jointPosition.dofCount);
                Assert.InRange(child.jointPosition[0], 0.399f, 0.401f);
            }

            // LocalPhysicsMode.Physics3D scene flushes articulation settings before reads and DOF writes
            var localScene = SceneManager.CreateScene("ArticulationLocalDrives", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            try
            {
                var localRootGo = new GameObject("LocalRoot");
                SceneManager.MoveGameObjectToScene(localRootGo, localScene);
                var localRoot = localRootGo.AddComponent<ArticulationBody>();
                localRoot.immovable = true;

                var localChildGo = new GameObject("LocalChild");
                localChildGo.transform.SetParent(localRootGo.transform, false);
                var localChild = localChildGo.AddComponent<ArticulationBody>();
                localChild.jointType = ArticulationJointType.RevoluteJoint;
                localChild.useGravity = false;

                localScene.GetPhysicsScene().Simulate(0.02f);
                localChild.maxJointVelocity = 5f;
                Assert.Equal(Compat.ArticulationPhysicsMeasured ? 5f : 0f, localChild.maxJointVelocity);

                localChild.anchorPosition = new Vector3(-1f, 0f, 0f);
                localChild.jointPosition = new ArticulationReducedSpace(0.35f);
                if (Compat.ArticulationPhysicsMeasured)
                {
                    Assert.False(localChild.m_SimulationSettingsDirty);
                    Assert.InRange(localChild.jointPosition[0], 0.349f, 0.351f);
                }
            }
            finally
            {
                SceneOperations.UnloadIfLoaded(localScene);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReturnsZeroReducedSpaceAndLogsIgnoredAccelerationSetter()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var root = MakeBody("UnmeasRoot");
            var child = MakeBody("UnmeasChild", root.transform);
            child.jointType = ArticulationJointType.RevoluteJoint;
            Assert.Equal(0, child.jointPosition.dofCount);
            Assert.Equal(0, child.jointVelocity.dofCount);
            Assert.Equal(0, child.jointAcceleration.dofCount);
            Assert.Equal(0, child.jointForce.dofCount);
            Assert.Equal(0f, child.maxJointVelocity);

            Stubs.Forget("UnityEngine.ArticulationBody.jointAcceleration.set");
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                typeof(ArticulationBody).GetProperty(nameof(ArticulationBody.jointAcceleration))
                    .SetValue(child, new ArticulationReducedSpace(1f));
            }
            finally { logger.logHandler = prev; }

            Assert.Contains(capture.Entries, e => e.Message.Contains("UnityEngine.ArticulationBody.jointAcceleration.set"));
        }
    }
}
