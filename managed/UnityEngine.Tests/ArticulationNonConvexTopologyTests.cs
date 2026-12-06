using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.LowLevelPhysics;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Physics")]
    public sealed class ArticulationNonConvexTopologyTests : IDisposable
    {
        readonly List<GameObject> m_Objects = new List<GameObject>();
        readonly List<Object> m_Assets = new List<Object>();
        readonly List<Scene> m_Scenes = new List<Scene>();
        readonly SimulationMode m_SavedSimMode;
        readonly Vector3 m_SavedGravity;

        public ArticulationNonConvexTopologyTests()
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
            for (int i = m_Assets.Count - 1; i >= 0; i--)
                if (m_Assets[i] != null) Object.DestroyImmediate(m_Assets[i]);
            m_Assets.Clear();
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

        Mesh MakeBoxMesh(string name, Vector3 center, Vector3 size)
        {
            Vector3 h = size * 0.5f;
            var verts = new Vector3[]
            {
                center + new Vector3(-h.x, -h.y, -h.z),
                center + new Vector3( h.x, -h.y, -h.z),
                center + new Vector3( h.x,  h.y, -h.z),
                center + new Vector3(-h.x,  h.y, -h.z),
                center + new Vector3(-h.x, -h.y,  h.z),
                center + new Vector3( h.x, -h.y,  h.z),
                center + new Vector3( h.x,  h.y,  h.z),
                center + new Vector3(-h.x,  h.y,  h.z),
            };
            var tris = new int[]
            {
                0, 2, 1, 0, 3, 2,
                4, 5, 6, 4, 6, 7,
                0, 1, 5, 0, 5, 4,
                2, 3, 7, 2, 7, 6,
                0, 4, 7, 0, 7, 3,
                1, 2, 6, 1, 6, 5,
            };
            var m = new Mesh { name = name, vertices = verts, triangles = tris };
            m.RecalculateBounds();
            m_Assets.Add(m);
            return m;
        }

        Mesh MakeDegenerateMesh(string name)
        {
            var m = new Mesh
            {
                name = name,
                vertices = new[] { Vector3.zero, Vector3.zero, Vector3.zero },
                triangles = new[] { 0, 1, 2 },
            };
            m.RecalculateBounds();
            m_Assets.Add(m);
            return m;
        }

        TerrainData MakeFlatTerrainData()
        {
            var td = new TerrainData();
            td.heightmapResolution = 33;
            td.size = new Vector3(10f, 5f, 10f);
            var h = new float[33, 33];
            for (int y = 0; y < 33; y++)
                for (int x = 0; x < 33; x++)
                    h[y, x] = 0.2f;
            td.SetHeights(0, 0, h);
            m_Assets.Add(td);
            return td;
        }

        static LogCapture BeginCapture(out ILogHandler previous)
        {
            previous = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            return capture;
        }

        [Fact]
        public void NonConvexMeshColliderAndTerrainColliderOnArticulationBody()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtNonConvexUnit", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var ps = localScene.GetPhysicsScene();

            var boxMesh = MakeBoxMesh("UnitOffsetBox", new Vector3(2f, 0f, 0f), new Vector3(2f, 1f, 2f));
            var boxMesh2 = MakeBoxMesh("UnitOffsetBox2", new Vector3(2f, 0f, 0f), new Vector3(2f, 1f, 2f));
            var degenMesh = MakeDegenerateMesh("UnitDegen");
            var emptyMesh = new Mesh { name = "UnitEmpty" };
            m_Assets.Add(emptyMesh);

            // 1. Nonconvex MeshCollider on ArticulationBody: rejected, error logged once per mesh,
            //    convex toggle restores/removes shape & CoM, isTrigger guard preserves flags.
            var go = new GameObject("ArtMeshToggle");
            SceneManager.MoveGameObjectToScene(go, localScene);
            go.transform.position = new Vector3(0f, 0f, 0f);
            var ab = go.AddComponent<ArticulationBody>();
            ab.immovable = true;

            var cap = BeginCapture(out var prev);
            MeshCollider mc;
            try
            {
                mc = go.AddComponent<MeshCollider>();
                mc.sharedMesh = boxMesh;
                ps.Simulate(0.02f);
            }
            finally { Debug.unityLogger.logHandler = prev; }

            Assert.Single(cap.Entries);
            Assert.Equal(LogType.Error, cap.Entries[0].Type);
            Assert.Contains("Concave Mesh Colliders are not supported when used with ArticulationBody GameObjects.", cap.Entries[0].Message);
            Assert.Null(mc.attachedArticulationBody);
            Assert.Equal(GeometryType.Invalid, mc.GeometryHolder.Type);
            Assert.Equal(Vector3.zero, mc.bounds.size);
            Assert.False(ps.Raycast(new Vector3(2f, 5f, 0f), Vector3.down, 20f));

            // Guard: isTrigger = true on concave MeshCollider logs error and leaves isTrigger false.
            cap = BeginCapture(out prev);
            try { mc.isTrigger = true; }
            finally { Debug.unityLogger.logHandler = prev; }
            Assert.False(mc.isTrigger);
            Assert.Single(cap.Entries);
            Assert.Contains("Triggers on concave MeshColliders are not supported", cap.Entries[0].Message);

            // Toggle convex true -> valid shape, attached, hits raycast, updates automatic centerOfMass.
            mc.convex = true;
            ps.Simulate(0.02f);
            Assert.Same(ab, mc.attachedArticulationBody);
            Assert.Equal(GeometryType.ConvexMesh, mc.GeometryHolder.Type);
            Assert.True(ps.Raycast(new Vector3(2f, 5f, 0f), Vector3.down, 20f));
            Assert.Equal(2f, ab.centerOfMass.x, 3);

            // Guard: convex = false while isTrigger = true logs error and keeps convex true.
            mc.isTrigger = true;
            cap = BeginCapture(out prev);
            try { mc.convex = false; }
            finally { Debug.unityLogger.logHandler = prev; }
            Assert.True(mc.convex);
            Assert.True(mc.isTrigger);
            Assert.Single(cap.Entries);

            // Clear trigger, toggle convex false -> rejected again without re-logging same mesh error.
            mc.isTrigger = false;
            cap = BeginCapture(out prev);
            try
            {
                mc.convex = false;
                ps.Simulate(0.02f);
            }
            finally { Debug.unityLogger.logHandler = prev; }
            Assert.Empty(cap.Entries);
            Assert.Null(mc.attachedArticulationBody);
            Assert.False(ps.Raycast(new Vector3(2f, 5f, 0f), Vector3.down, 20f));

            // Swapping to a new mesh re-logs the concave error.
            cap = BeginCapture(out prev);
            try
            {
                mc.sharedMesh = boxMesh2;
                ps.Simulate(0.02f);
            }
            finally { Debug.unityLogger.logHandler = prev; }
            Assert.Single(cap.Entries);
            Assert.Contains("UnitOffsetBox2", cap.Entries[0].Message);

            // Edge cases: empty and degenerate meshes do not crash when convex is toggled.
            mc.sharedMesh = emptyMesh;
            mc.convex = true;
            ps.Simulate(0.02f);
            mc.sharedMesh = degenMesh;
            mc.convex = false;
            ps.Simulate(0.02f);
            mc.convex = true;
            ps.Simulate(0.02f);
            Assert.False(ps.Raycast(new Vector3(2f, 5f, 0f), Vector3.down, 20f));

            // 2. Lifecycle: child nonconvex MeshCollider becomes static when ancestor ArticulationBody
            //    is disabled, stays shapeless across SetParent(null) until enabled toggles, and is
            //    rejected again when reparented with an active shape.
            var parentGo = new GameObject("LifeParent");
            SceneManager.MoveGameObjectToScene(parentGo, localScene);
            parentGo.transform.position = new Vector3(20f, 0f, 0f);
            var parentAb = parentGo.AddComponent<ArticulationBody>();
            parentAb.immovable = true;

            var childGo = new GameObject("LifeChild");
            childGo.transform.SetParent(parentGo.transform, false);
            var childMc = childGo.AddComponent<MeshCollider>();
            childMc.sharedMesh = boxMesh;
            ps.Simulate(0.02f);
            Assert.False(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            parentAb.enabled = false;
            ps.Simulate(0.02f);
            Assert.True(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            parentAb.enabled = true;
            ps.Simulate(0.02f);
            Assert.False(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            childGo.transform.SetParent(null, true);
            ps.Simulate(0.02f);
            Assert.False(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            childMc.enabled = false;
            childMc.enabled = true;
            ps.Simulate(0.02f);
            Assert.True(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            childGo.transform.SetParent(parentGo.transform, true);
            ps.Simulate(0.02f);
            Assert.False(ps.Raycast(new Vector3(22f, 5f, 0f), Vector3.down, 20f));

            // 3. TerrainCollider: same-GO conflict returns null and logs conflict; child GO under
            //    ArticulationBody or Rigidbody is rejected with null owner and Invalid geometry.
            var td = MakeFlatTerrainData();
            var sameGo = new GameObject("TerrainSameGo");
            SceneManager.MoveGameObjectToScene(sameGo, localScene);
            sameGo.AddComponent<ArticulationBody>();
            var engineLogs = new List<(LogType Type, string Message)>();
            void OnLog(string condition, string stackTrace, LogType type) => engineLogs.Add((type, condition));
            Application.logMessageReceived += OnLog;
            TerrainCollider rejectedSame;
            try { rejectedSame = sameGo.AddComponent<TerrainCollider>(); }
            finally { Application.logMessageReceived -= OnLog; }
            Assert.Null(rejectedSame);
            Assert.Contains(engineLogs, e => e.Type == LogType.Log && e.Message.Contains("conflicts with the existing 'ArticulationBody' derived component!"));

            var tcParent = new GameObject("TerrainArtParent");
            SceneManager.MoveGameObjectToScene(tcParent, localScene);
            tcParent.transform.position = new Vector3(40f, 0f, 0f);
            var tcAb = tcParent.AddComponent<ArticulationBody>();
            tcAb.immovable = true;
            var tcChild = new GameObject("TerrainArtChild");
            tcChild.transform.SetParent(tcParent.transform, false);
            cap = BeginCapture(out prev);
            TerrainCollider tc;
            try
            {
                tc = tcChild.AddComponent<TerrainCollider>();
                tc.terrainData = td;
                ps.Simulate(0.02f);
            }
            finally { Debug.unityLogger.logHandler = prev; }
            Assert.Contains(cap.Entries, e => e.Type == LogType.Error && e.Message.Contains("TerrainCollider cannot be part of Rigidbody or ArticulationBody hierarchies."));
            Assert.Null(tc.attachedArticulationBody);
            Assert.Equal(GeometryType.Invalid, tc.GeometryHolder.Type);
            Assert.False(ps.Raycast(new Vector3(45f, 5f, 5f), Vector3.down, 20f));

            tcAb.enabled = false;
            ps.Simulate(0.02f);
            Assert.True(ps.Raycast(new Vector3(45f, 5f, 5f), Vector3.down, 20f));

            var rbParent = new GameObject("TerrainRbParent");
            SceneManager.MoveGameObjectToScene(rbParent, localScene);
            rbParent.transform.position = new Vector3(70f, 0f, 0f);
            var rbOwner = rbParent.AddComponent<Rigidbody>();
            rbOwner.isKinematic = true;
            var tcRbChild = new GameObject("TerrainRbChild");
            tcRbChild.transform.SetParent(rbParent.transform, false);
            var tcRb = tcRbChild.AddComponent<TerrainCollider>();
            tcRb.terrainData = td;
            ps.Simulate(0.02f);
            Assert.Null(tcRb.attachedRigidbody);
            Assert.False(ps.Raycast(new Vector3(75f, 5f, 5f), Vector3.down, 20f));

            // Regression: WheelCollider has no native PxShape (m_Shape == 0) but still reports attachedRigidbody.
            var wheelChild = new GameObject("WheelChild");
            wheelChild.transform.SetParent(rbParent.transform, false);
            var wc = wheelChild.AddComponent<WheelCollider>();
            ps.Simulate(0.02f);
            Assert.Same(rbOwner, wc.attachedRigidbody);
        }

        [Fact]
        public void LiveJointEditsAndHierarchyTopologyMutationsMatchMeasuredBehavior()
        {
            if (!Compat.ArticulationPhysicsMeasured) return;
            var localScene = SceneManager.CreateScene("ArtTopologyUnit", new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            m_Scenes.Add(localScene);
            var ps = localScene.GetPhysicsScene();

            ArticulationBody MakeLink(string name, Vector3 pos, Transform parent = null)
            {
                var go = new GameObject(name);
                if (parent != null)
                {
                    go.transform.SetParent(parent, false);
                    go.transform.localPosition = pos;
                }
                else
                {
                    SceneManager.MoveGameObjectToScene(go, localScene);
                    go.transform.position = pos;
                }
                go.AddComponent<BoxCollider>().size = Vector3.one * 0.5f;
                var ab = go.AddComponent<ArticulationBody>();
                ab.mass = 1f;
                ab.linearDamping = 0f;
                ab.angularDamping = 0f;
                ab.jointFriction = 0f;
                return ab;
            }

            // 1. Clean fresh-link control: FixedJoint -> PrismaticJoint (Y only) after stepping slides strictly along Y.
            var ctrlRoot = MakeLink("CtrlRoot", new Vector3(0f, 20f, 0f));
            ctrlRoot.immovable = true;
            var ctrlLink = MakeLink("CtrlLink", new Vector3(2f, 0f, 0f), ctrlRoot.transform);
            ctrlLink.jointType = ArticulationJointType.FixedJoint;
            ctrlLink.anchorRotation = Quaternion.identity;
            for (int i = 0; i < 3; i++) ps.Simulate(0.02f);
            Assert.Equal(0, ctrlLink.dofCount);
            Vector3 p0 = ctrlLink.transform.position;

            ctrlLink.jointType = ArticulationJointType.PrismaticJoint;
            ctrlLink.linearLockX = ArticulationDofLock.LockedMotion;
            ctrlLink.linearLockY = ArticulationDofLock.FreeMotion;
            ctrlLink.linearLockZ = ArticulationDofLock.LockedMotion;
            Assert.Equal(1, ctrlLink.dofCount);
            var jac = new ArticulationJacobian();
            Assert.Equal(6, ctrlRoot.GetDenseJacobian(ref jac));
            Assert.Equal(6, jac.rows);
            Assert.Equal(1, jac.columns);

            for (int i = 0; i < 5; i++) ps.Simulate(0.02f);
            Vector3 delta = ctrlLink.transform.position - p0;
            Assert.True(Mathf.Abs(delta.x) < 1e-4f, $"Expected no X drift, got {delta.x}");
            Assert.True(delta.y < -0.04f, $"Expected downward Y slide, got {delta.y}");

            // Wake sleeping tree on live jointType edit.
            ctrlRoot.Sleep();
            Assert.True(ctrlRoot.IsSleeping());
            ctrlLink.jointType = ArticulationJointType.FixedJoint;
            Assert.False(ctrlRoot.IsSleeping());
            Assert.Equal(0, ctrlLink.dofCount);

            // 2. All-axes-locked fallback control across Revolute, Prismatic, Spherical.
            var lockRoot = MakeLink("LockRoot", new Vector3(20f, 20f, 0f));
            lockRoot.immovable = true;
            var lockRev = MakeLink("LockRev", new Vector3(2f, 0f, 0f), lockRoot.transform);
            lockRev.jointType = ArticulationJointType.RevoluteJoint;
            lockRev.twistLock = ArticulationDofLock.LockedMotion;
            var lockPris = MakeLink("LockPris", new Vector3(0f, 0f, 2f), lockRoot.transform);
            lockPris.jointType = ArticulationJointType.PrismaticJoint;
            lockPris.linearLockX = ArticulationDofLock.LockedMotion;
            lockPris.linearLockY = ArticulationDofLock.LockedMotion;
            lockPris.linearLockZ = ArticulationDofLock.LockedMotion;
            var lockSph = MakeLink("LockSph", new Vector3(-2f, 0f, 0f), lockRoot.transform);
            lockSph.jointType = ArticulationJointType.SphericalJoint;
            lockSph.twistLock = ArticulationDofLock.LockedMotion;
            lockSph.swingYLock = ArticulationDofLock.LockedMotion;
            lockSph.swingZLock = ArticulationDofLock.LockedMotion;
            Assert.Equal(1, lockRev.dofCount);
            Assert.Equal(1, lockPris.dofCount);
            Assert.Equal(3, lockSph.dofCount);

            // 3. Live reparenting: preserve sibling velocity, link ordering, and built parent anchors.
            var rootA = MakeLink("RepA", new Vector3(40f, 20f, 0f));
            rootA.immovable = true;
            var sibA = MakeLink("SibA", new Vector3(-2f, 0f, 0f), rootA.transform);
            sibA.jointType = ArticulationJointType.PrismaticJoint;
            sibA.linearLockX = ArticulationDofLock.LockedMotion;
            sibA.linearLockY = ArticulationDofLock.FreeMotion;
            sibA.linearLockZ = ArticulationDofLock.LockedMotion;
            sibA.anchorRotation = Quaternion.identity;
            var subB = MakeLink("SubB", new Vector3(2f, 0f, 0f), rootA.transform);
            subB.jointType = ArticulationJointType.RevoluteJoint;
            var subC = MakeLink("SubC", new Vector3(0f, -2f, 0f), subB.transform);
            subC.jointType = ArticulationJointType.PrismaticJoint;
            subC.linearLockX = ArticulationDofLock.FreeMotion;
            subC.linearLockY = ArticulationDofLock.LockedMotion;
            subC.linearLockZ = ArticulationDofLock.LockedMotion;

            var rootB = MakeLink("RepB", new Vector3(60f, 20f, 0f));
            rootB.immovable = true;
            var childB = MakeLink("ChildB", new Vector3(-3f, 0f, 0f), rootB.transform);
            childB.jointType = ArticulationJointType.PrismaticJoint;
            childB.linearLockX = ArticulationDofLock.LockedMotion;
            childB.linearLockY = ArticulationDofLock.FreeMotion;
            childB.linearLockZ = ArticulationDofLock.LockedMotion;
            childB.anchorRotation = Quaternion.identity;

            for (int i = 0; i < 5; i++) ps.Simulate(0.02f);
            Vector3 sibVelBefore = sibA.linearVelocity;
            float sibJpBefore = sibA.jointPosition[0];
            Vector3 childBVelBefore = childB.linearVelocity;
            Assert.True(sibVelBefore.y < -0.5f);

            // Regression: no-op SetParent and reparenting under a plain intermediate child of the same
            // articulation link do not reorder links or reset reduced joint state.
            int sibIdxBefore = sibA.index;
            int subBIdxBefore = subB.index;
            sibA.transform.SetParent(rootA.transform, true);
            Assert.Equal(sibIdxBefore, sibA.index);
            Assert.Equal(subBIdxBefore, subB.index);
            Assert.Equal(sibJpBefore, sibA.jointPosition[0], 5);

            var plainWrapper = new GameObject("PlainWrapper");
            plainWrapper.transform.SetParent(rootA.transform, false);
            sibA.transform.SetParent(plainWrapper.transform, true);
            Assert.Equal(sibIdxBefore, sibA.index);
            Assert.Equal(subBIdxBefore, subB.index);
            Assert.Equal(sibJpBefore, sibA.jointPosition[0], 5);

            // Detach subB -> subC to standalone movable root.
            subB.transform.SetParent(null, true);
            Assert.True(subB.isRoot);
            Assert.Equal(0, subB.index);
            Assert.Equal(1, subC.index);
            Assert.Equal(sibVelBefore.y, sibA.linearVelocity.y, 4);
            Assert.Equal(0f, sibA.jointPosition[0], 5);

            // Attach subB -> subC under rootB: rootB=0, childB=1, subB=2, subC=3; childB keeps velocity.
            subB.transform.SetParent(rootB.transform, true);
            Assert.Equal(0, rootB.index);
            Assert.Equal(1, childB.index);
            Assert.Equal(2, subB.index);
            Assert.Equal(3, subC.index);
            Assert.Equal(childBVelBefore.y, childB.linearVelocity.y, 4);

            // Disable/re-enable intermediate link and check inactive properties.
            var midGo = new GameObject("DynMid");
            midGo.transform.SetParent(rootA.transform, false);
            midGo.transform.localPosition = new Vector3(2f, 0f, 0f);
            var leaf = MakeLink("DynLeaf", new Vector3(2f, 0f, 0f), midGo.transform);
            leaf.jointType = ArticulationJointType.RevoluteJoint;
            ps.Simulate(0.02f);

            var midAb = midGo.AddComponent<ArticulationBody>();
            midAb.jointType = ArticulationJointType.PrismaticJoint;
            Assert.Equal(1, midAb.dofCount);
            Assert.True(midAb.index > 0);
            Assert.True(leaf.index > midAb.index);

            midAb.enabled = false;
            Assert.Equal(-1, midAb.index);
            Assert.Equal(0, midAb.dofCount);
            var starts = new List<int>();
            Assert.Equal(0, midAb.GetDofStartIndices(starts));
            Assert.Empty(starts);
            var jps = new List<float>();
            Assert.Equal(0, midAb.GetJointPositions(jps));
            Assert.Equal(0, midAb.GetDenseJacobian(ref jac));

            midAb.enabled = true;
            Assert.True(midAb.index > 0);
            Assert.Equal(1, midAb.dofCount);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsFallbackBehavior()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredArtTopology");
            m_Objects.Add(go);
            var rb = go.AddComponent<Rigidbody>();
            // On unmeasured releases, same-GO TerrainCollider is not rejected by BodyTerrainConflict.
            var tc = go.AddComponent<TerrainCollider>();
            Assert.NotNull(tc);
            Assert.Same(rb, tc.attachedRigidbody);

            var rootGo = new GameObject("UnmeasuredArtRoot");
            m_Objects.Add(rootGo);
            var root = rootGo.AddComponent<ArticulationBody>();
            root.enabled = false;
            Assert.Equal(0, root.index);

            var childGo = new GameObject("UnmeasuredArtChild");
            childGo.transform.SetParent(rootGo.transform, false);
            var child = childGo.AddComponent<ArticulationBody>();
            child.jointType = ArticulationJointType.RevoluteJoint;
            child.twistLock = ArticulationDofLock.LockedMotion;
            Assert.Equal(0, child.dofCount);
        }
    }
}
