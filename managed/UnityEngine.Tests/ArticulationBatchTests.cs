using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationBatchTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationBatchTests()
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
        public void LocalPhysicsBatchDriveTargetsAndDriveForcesMatchReducedCoordinates()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtBatchLocal", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var physicsScene = localScene.GetPhysicsScene();

            var rootGo = new GameObject("LocalBatchRoot");
            SceneManager.MoveGameObjectToScene(rootGo, localScene);
            rootGo.AddComponent<BoxCollider>();
            var root = rootGo.AddComponent<ArticulationBody>();
            root.immovable = true;
            root.useGravity = false;

            var revGo = new GameObject("LocalBatchRev");
            revGo.transform.SetParent(rootGo.transform, false);
            revGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            revGo.AddComponent<BoxCollider>();
            var rev = revGo.AddComponent<ArticulationBody>();
            rev.jointType = ArticulationJointType.RevoluteJoint;
            rev.useGravity = false;
            rev.xDrive = new ArticulationDrive { stiffness = 1000f, damping = 5f, forceLimit = 12f, driveType = ArticulationDriveType.Force };

            var sph2Go = new GameObject("LocalBatchSph2");
            sph2Go.transform.SetParent(revGo.transform, false);
            sph2Go.transform.localPosition = new Vector3(0f, -1f, 0f);
            sph2Go.AddComponent<BoxCollider>();
            var sph2 = sph2Go.AddComponent<ArticulationBody>();
            sph2.jointType = ArticulationJointType.SphericalJoint;
            sph2.twistLock = ArticulationDofLock.LockedMotion;
            sph2.swingYLock = ArticulationDofLock.FreeMotion;
            sph2.swingZLock = ArticulationDofLock.FreeMotion;
            sph2.useGravity = false;

            Assert.Equal(3, sph2.dofCount);

            var targets = new List<float> { 0.5f, 0f, 0.25f, -0.25f };
            root.SetDriveTargets(targets);
            Assert.Equal(28.6479f, rev.xDrive.target, 3);
            Assert.Equal(14.3239f, sph2.yDrive.target, 3);
            Assert.Equal(-14.3239f, sph2.zDrive.target, 3);

            var readTargets = new List<float>();
            Assert.Equal(4, root.GetDriveTargets(readTargets));
            Assert.Equal(0.5f, readTargets[0], 4);
            Assert.Equal(0.25f, readTargets[2], 4);
            Assert.Equal(-0.25f, readTargets[3], 4);

            physicsScene.Simulate(0.02f);

            var driveForces = new List<float>();
            Assert.Equal(4, root.GetDriveForces(driveForces));
            Assert.Equal(12f, driveForces[0], 3);
            Assert.Equal(1, rev.driveForce.dofCount);
            Assert.Equal(12f, rev.driveForce[0], 3);

            // Empty list on 0-DOF single immovable root succeeds with 0 errors.
            var zeroGo = new GameObject("LocalBatchZero");
            SceneManager.MoveGameObjectToScene(zeroGo, localScene);
            var zero = zeroGo.AddComponent<ArticulationBody>();
            zero.immovable = true;

            // Obsolete SetJointAccelerations validates list size and leaves GetJointAccelerations unchanged.
            var setAcc = typeof(ArticulationBody).GetMethod("SetJointAccelerations", BindingFlags.Instance | BindingFlags.Public)!;
            var accs = new List<float>();
            root.GetJointAccelerations(accs);
            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                zero.SetJointPositions(new List<float>());
                zero.SetJointPositions(null);
                zero.SetDriveTargets(new List<float>());
                zero.SetDriveTargets(null);
                zero.SetDriveTargetVelocities(null);
                setAcc.Invoke(zero, new object?[] { null });
                setAcc.Invoke(root, new object[] { new List<float> { 1f, 2f, 3f, 4f } });
            }
            finally { logger.logHandler = prev; }
            Assert.Empty(capture.Entries);
            var accsAfter = new List<float>();
            Assert.Equal(4, root.GetJointAccelerations(accsAfter));
            Assert.Equal(accs, accsAfter);

            capture.Entries.Clear();
            logger.logHandler = capture;
            try
            {
                setAcc.Invoke(root, new object[] { new List<float> { 1f } });
                setAcc.Invoke(root, new object?[] { null });
            }
            finally { logger.logHandler = prev; }
            Assert.Equal(2, capture.Entries.Count);
            Assert.Contains("Articulation cache size (4) does not match supplied list size (1)", capture.Entries[0].Message);
            Assert.Contains("Articulation cache size (4) does not match supplied list size (0)", capture.Entries[1].Message);

            // Control outside probe setup: Z-axis prismatic and 1-DOF Z-swing spherical joints.
            var zRootGo = new GameObject("ZAxisRoot");
            SceneManager.MoveGameObjectToScene(zRootGo, localScene);
            zRootGo.AddComponent<BoxCollider>();
            var zRoot = zRootGo.AddComponent<ArticulationBody>();
            zRoot.immovable = true;
            zRoot.useGravity = false;

            var zPrisGo = new GameObject("ZPris");
            zPrisGo.transform.SetParent(zRootGo.transform, false);
            zPrisGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            zPrisGo.AddComponent<BoxCollider>();
            var zPris = zPrisGo.AddComponent<ArticulationBody>();
            zPris.jointType = ArticulationJointType.PrismaticJoint;
            zPris.linearLockX = ArticulationDofLock.LockedMotion;
            zPris.linearLockY = ArticulationDofLock.LockedMotion;
            zPris.linearLockZ = ArticulationDofLock.FreeMotion;
            zPris.useGravity = false;

            var zSphGo = new GameObject("ZSph");
            zSphGo.transform.SetParent(zPrisGo.transform, false);
            zSphGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            zSphGo.AddComponent<BoxCollider>();
            var zSph = zSphGo.AddComponent<ArticulationBody>();
            zSph.jointType = ArticulationJointType.SphericalJoint;
            zSph.twistLock = ArticulationDofLock.LockedMotion;
            zSph.swingYLock = ArticulationDofLock.LockedMotion;
            zSph.swingZLock = ArticulationDofLock.FreeMotion;
            zSph.useGravity = false;

            zRoot.SetDriveTargets(new List<float> { 2.5f, 0.5f });
            zRoot.SetDriveTargetVelocities(new List<float> { -1.5f, 1.0f });
            Assert.Equal(2.5f, zPris.zDrive.target, 4);
            Assert.Equal(-1.5f, zPris.zDrive.targetVelocity, 4);
            Assert.Equal(28.6479f, zSph.zDrive.target, 3);
            Assert.Equal(57.2958f, zSph.zDrive.targetVelocity, 3);
            var zTargets = new List<float>();
            var zTargetVels = new List<float>();
            Assert.Equal(2, zRoot.GetDriveTargets(zTargets));
            Assert.Equal(2, zRoot.GetDriveTargetVelocities(zTargetVels));
            Assert.Equal(2.5f, zTargets[0], 4);
            Assert.Equal(0.5f, zTargets[1], 4);
            Assert.Equal(-1.5f, zTargetVels[0], 4);
            Assert.Equal(1.0f, zTargetVels[1], 4);

            Object.DestroyImmediate(zRootGo);
            Object.DestroyImmediate(zeroGo);
            Object.DestroyImmediate(rootGo);
        }

        [Fact]
        public void BranchingTreeBreadthFirstDriveForcesMatchPerLinkLimits()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtBatchBranch", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var physicsScene = localScene.GetPhysicsScene();

            // Breadth-first registration order: Root(0) -> LeftArm(1), RightArm(2); then LeftHand(3, parent=LeftArm).
            var rootGo = new GameObject("BranchRoot");
            SceneManager.MoveGameObjectToScene(rootGo, localScene);
            rootGo.AddComponent<BoxCollider>();
            var root = rootGo.AddComponent<ArticulationBody>();
            root.immovable = true;
            root.useGravity = false;

            var leftArmGo = new GameObject("LeftArm");
            leftArmGo.transform.SetParent(rootGo.transform, false);
            leftArmGo.transform.localPosition = new Vector3(-2f, -1f, 0f);
            leftArmGo.AddComponent<BoxCollider>();
            var leftArm = leftArmGo.AddComponent<ArticulationBody>();
            leftArm.jointType = ArticulationJointType.RevoluteJoint;
            leftArm.useGravity = false;
            leftArm.xDrive = new ArticulationDrive { stiffness = 10000f, damping = 0f, forceLimit = 10f, target = 90f, driveType = ArticulationDriveType.Force };

            var rightArmGo = new GameObject("RightArm");
            rightArmGo.transform.SetParent(rootGo.transform, false);
            rightArmGo.transform.localPosition = new Vector3(2f, -1f, 0f);
            rightArmGo.AddComponent<BoxCollider>();
            var rightArm = rightArmGo.AddComponent<ArticulationBody>();
            rightArm.jointType = ArticulationJointType.RevoluteJoint;
            rightArm.useGravity = false;
            rightArm.xDrive = new ArticulationDrive { stiffness = 10000f, damping = 0f, forceLimit = 20f, target = 90f, driveType = ArticulationDriveType.Force };

            var leftHandGo = new GameObject("LeftHand");
            leftHandGo.transform.SetParent(leftArmGo.transform, false);
            leftHandGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            leftHandGo.AddComponent<BoxCollider>();
            var leftHand = leftHandGo.AddComponent<ArticulationBody>();
            leftHand.jointType = ArticulationJointType.RevoluteJoint;
            leftHand.useGravity = false;
            leftHand.xDrive = new ArticulationDrive { stiffness = 10000f, damping = 0f, forceLimit = 30f, target = 90f, driveType = ArticulationDriveType.Force };

            physicsScene.Simulate(0.02f);

            // Confirm breadth-first link indices (LeftArm=1, RightArm=2, LeftHand=3) so DFS constraint order differs.
            Assert.Equal(1, leftArm.index);
            Assert.Equal(2, rightArm.index);
            Assert.Equal(3, leftHand.index);

            var starts = new List<int>();
            Assert.Equal(3, root.GetDofStartIndices(starts));
            var driveForces = new List<float>();
            Assert.Equal(3, root.GetDriveForces(driveForces));

            Assert.Equal(10f, leftArm.driveForce[0], 3);
            Assert.Equal(20f, rightArm.driveForce[0], 3);
            Assert.Equal(30f, leftHand.driveForce[0], 3);
            Assert.Equal(10f, driveForces[starts[leftArm.index]], 3);
            Assert.Equal(20f, driveForces[starts[rightArm.index]], 3);
            Assert.Equal(30f, driveForces[starts[leftHand.index]], 3);

            Object.DestroyImmediate(rootGo);
        }

        [Fact]
        public void LockedRevoluteJointAndNonFiniteBatchInputsAreHandledSafely()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtBatchEdge", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);

            // 1. Single fixed child (0 total DOFs): GetDriveTargets == 0, SetDriveTargets([]) succeeds.
            var lockOnlyRootGo = new GameObject("LockOnlyRoot");
            SceneManager.MoveGameObjectToScene(lockOnlyRootGo, localScene);
            lockOnlyRootGo.AddComponent<BoxCollider>();
            var lockOnlyRoot = lockOnlyRootGo.AddComponent<ArticulationBody>();
            lockOnlyRoot.immovable = true;

            var lockOnlyChildGo = new GameObject("LockOnlyChild");
            lockOnlyChildGo.transform.SetParent(lockOnlyRootGo.transform, false);
            lockOnlyChildGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            lockOnlyChildGo.AddComponent<BoxCollider>();
            var lockOnlyChild = lockOnlyChildGo.AddComponent<ArticulationBody>();
            lockOnlyChild.jointType = ArticulationJointType.FixedJoint;

            Assert.Equal(0, lockOnlyChild.dofCount);
            var emptyBuf = new List<float>();
            Assert.Equal(0, lockOnlyRoot.GetDriveTargets(emptyBuf));
            Assert.Empty(emptyBuf);
            lockOnlyRoot.SetDriveTargets(new List<float>());
            lockOnlyRoot.SetDriveTargetVelocities(new List<float>());

            // 1b. RevoluteJoint with twistLock == LockedMotion falls back to 1 free twist DOF in 6000.0
            //     (matches Unity 6000.0.71f1, tests/projects/jointprojection articulation-topology alllocked/*).
            lockOnlyChild.jointType = ArticulationJointType.RevoluteJoint;
            lockOnlyChild.twistLock = ArticulationDofLock.LockedMotion;
            Assert.Equal(1, lockOnlyChild.dofCount);
            lockOnlyChild.jointType = ArticulationJointType.FixedJoint;
            Assert.Equal(0, lockOnlyChild.dofCount);

            // 2. Fixed child followed by unlocked revolute (1 total DOF): indices align without throwing.
            var unlockedChildGo = new GameObject("UnlockedChild");
            unlockedChildGo.transform.SetParent(lockOnlyChildGo.transform, false);
            unlockedChildGo.transform.localPosition = new Vector3(0f, -1f, 0f);
            unlockedChildGo.AddComponent<BoxCollider>();
            var unlockedChild = unlockedChildGo.AddComponent<ArticulationBody>();
            unlockedChild.jointType = ArticulationJointType.RevoluteJoint;
            unlockedChild.twistLock = ArticulationDofLock.FreeMotion;

            var oneTarget = new List<float>();
            Assert.Equal(1, lockOnlyRoot.GetDriveTargets(oneTarget));
            Assert.Single(oneTarget);
            lockOnlyRoot.SetDriveTargets(new List<float> { 0.5f });
            lockOnlyRoot.SetDriveTargetVelocities(new List<float> { 1.0f });
            Assert.Equal(0f, lockOnlyChild.xDrive.target, 4);
            Assert.Equal(28.6479f, unlockedChild.xDrive.target, 3);
            Assert.Equal(57.2958f, unlockedChild.xDrive.targetVelocity, 3);

            // 3. Non-finite batch cache inputs do not corrupt prior finite state, and wrong length still logs mismatch.
            lockOnlyRoot.SetJointPositions(new List<float> { 0.25f });
            lockOnlyRoot.SetJointVelocities(new List<float> { 0.75f });
            lockOnlyRoot.SetJointForces(new List<float> { 1.5f });

            lockOnlyRoot.SetJointPositions(new List<float> { float.NaN });
            lockOnlyRoot.SetJointPositions(new List<float> { float.PositiveInfinity });
            lockOnlyRoot.SetJointVelocities(new List<float> { float.NegativeInfinity });
            lockOnlyRoot.SetJointForces(new List<float> { float.NaN });

            var pos = new List<float>();
            var vel = new List<float>();
            var frc = new List<float>();
            Assert.Equal(1, lockOnlyRoot.GetJointPositions(pos));
            Assert.Equal(1, lockOnlyRoot.GetJointVelocities(vel));
            Assert.Equal(1, lockOnlyRoot.GetJointForces(frc));
            Assert.Equal(0.25f, pos[0], 4);
            Assert.Equal(0.75f, vel[0], 4);
            Assert.Equal(1.5f, frc[0], 4);
            Assert.True(float.IsFinite(unlockedChildGo.transform.position.y));

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                lockOnlyRoot.SetJointPositions(new List<float> { float.NaN, 1f });
            }
            finally { logger.logHandler = prev; }
            Assert.Single(capture.Entries);
            Assert.Contains("Articulation cache size (1) does not match supplied list size (2)", capture.Entries[0].Message);

            Object.DestroyImmediate(lockOnlyRootGo);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLoudStubsForBatchAndDriveForceMembers()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredBatchArt");
            m_Objects.Add(go);
            var ab = go.AddComponent<ArticulationBody>();
            var buf = new List<float>();

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new LogCapture();
            logger.logHandler = capture;
            try
            {
                string[] members =
                {
                    "UnityEngine.ArticulationBody.driveForce",
                    "UnityEngine.ArticulationBody.GetJointPositions",
                    "UnityEngine.ArticulationBody.SetJointPositions",
                    "UnityEngine.ArticulationBody.GetJointVelocities",
                    "UnityEngine.ArticulationBody.SetJointVelocities",
                    "UnityEngine.ArticulationBody.GetJointAccelerations",
                    "UnityEngine.ArticulationBody.SetJointAccelerations",
                    "UnityEngine.ArticulationBody.GetJointForces",
                    "UnityEngine.ArticulationBody.SetJointForces",
                    "UnityEngine.ArticulationBody.GetDriveForces",
                    "UnityEngine.ArticulationBody.GetDriveTargets",
                    "UnityEngine.ArticulationBody.SetDriveTargets",
                    "UnityEngine.ArticulationBody.GetDriveTargetVelocities",
                    "UnityEngine.ArticulationBody.SetDriveTargetVelocities",
                };
                foreach (var m in members) Stubs.Forget(m);

                Assert.Equal(0, ab.driveForce.dofCount);
                Assert.Equal(0, ab.GetJointPositions(buf));
                ab.SetJointPositions(buf);
                Assert.Equal(0, ab.GetJointVelocities(buf));
                ab.SetJointVelocities(buf);
                Assert.Equal(0, ab.GetJointAccelerations(buf));
                typeof(ArticulationBody).GetMethod("SetJointAccelerations", BindingFlags.Instance | BindingFlags.Public)!
                    .Invoke(ab, new object[] { buf });
                Assert.Equal(0, ab.GetJointForces(buf));
                ab.SetJointForces(buf);
                Assert.Equal(0, ab.GetDriveForces(buf));
                Assert.Equal(0, ab.GetDriveTargets(buf));
                ab.SetDriveTargets(buf);
                Assert.Equal(0, ab.GetDriveTargetVelocities(buf));
                ab.SetDriveTargetVelocities(buf);

                foreach (var m in members)
                    Assert.Contains(capture.Entries, e => e.Message.Contains(m));
            }
            finally { logger.logHandler = prev; }
        }
    }
}
