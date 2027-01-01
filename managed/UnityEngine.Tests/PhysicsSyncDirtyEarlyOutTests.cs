using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for the transform-dirty early-out in
    /// <see cref="PhysicsWorld.SyncCurrent"/> and <see cref="Physics2DWorld.SyncCurrent"/>:
    /// verifies unchanged scenes skip per-body/per-collider iteration and FFI work, while parent
    /// moves, child moves, rigidbody teleports, reparenting, enable/disable, SetActive, and layer
    /// changes still force a full sync.</summary>
    [Collection("Physics")]
    public sealed class PhysicsSyncDirtyEarlyOutTests : IDisposable
    {
        const float Dt = 0.02f;
        static readonly Vector3 Origin3D = new Vector3(0f, 0f, -3100f);
        static readonly Vector2 Origin2D = new Vector2(-3100f, 0f);

        readonly List<Object> m_Made = new List<Object>();
        readonly bool m_AutoSync3D;
        readonly SimulationMode m_Mode3D;
        readonly bool m_AutoSync2D;
        readonly SimulationMode2D m_Mode2D;

        public PhysicsSyncDirtyEarlyOutTests()
        {
            // Drain any pending async scene unloads from prior tests so leaked local physics
            // worlds (e.g. with TerrainColliders) do not force full syncs during early-out checks.
            for (int pass = 0; pass < 16; pass++) SceneManagerInternal.ProcessPending();
            m_AutoSync3D = Physics.autoSyncTransforms;
            m_Mode3D = Physics.simulationMode;
            m_AutoSync2D = Physics2D.autoSyncTransforms;
            m_Mode2D = Physics2D.simulationMode;

            Physics.autoSyncTransforms = true;
            Physics.simulationMode = SimulationMode.Script;
            Physics2D.autoSyncTransforms = true;
            Physics2D.simulationMode = SimulationMode2D.Script;
        }

        public void Dispose()
        {
            for (int i = 0; i < m_Made.Count; i++)
                if (m_Made[i] != null && !m_Made[i].m_Destroyed)
                    Object.DestroyImmediate(m_Made[i]);
            Physics.SyncTransforms();
            Physics2D.SyncTransforms();
            Physics.autoSyncTransforms = m_AutoSync3D;
            Physics.simulationMode = m_Mode3D;
            Physics2D.autoSyncTransforms = m_AutoSync2D;
            Physics2D.simulationMode = m_Mode2D;
        }

        GameObject MakeGo(string name, Vector3 pos)
        {
            var go = new GameObject(name);
            go.transform.position = pos;
            m_Made.Add(go);
            return go;
        }

        [Fact]
        public void Physics3D_UnchangedSceneSkipsSync_AndAllControlsInvalidate()
        {
            var parent = MakeGo("SyncParent3D", Origin3D);
            var child = MakeGo("SyncChild3D", Vector3.zero);
            child.transform.SetParent(parent.transform, worldPositionStays: false);
            var col = child.AddComponent<BoxCollider>();
            col.size = Vector3.one;

            var bodyGo = MakeGo("SyncBody3D", Origin3D + new Vector3(10f, 0f, 0f));
            var rb = bodyGo.AddComponent<Rigidbody>();
            rb.isKinematic = true;
            bodyGo.AddComponent<BoxCollider>().size = Vector3.one;

            // First sync runs full pass.
            Physics.SyncTransforms();
            long full0 = PhysicsWorld.s_SyncFullRuns;
            long skip0 = PhysicsWorld.s_SyncSkippedRuns;

            // Repeated SyncTransforms and autoSyncTransforms raycasts with nothing changed must skip.
            Physics.SyncTransforms();
            Physics.SyncTransforms();
            Assert.True(Physics.Raycast(Origin3D + new Vector3(0f, 0f, -5f), Vector3.forward, out _, 10f));
            Assert.Equal(full0, PhysicsWorld.s_SyncFullRuns);
            Assert.True(PhysicsWorld.s_SyncSkippedRuns - skip0 >= 3);

            // Control 1: parent moved -> child collider moves with it.
            long fullBefore = PhysicsWorld.s_SyncFullRuns;
            parent.transform.position = Origin3D + new Vector3(0f, 6f, 0f);
            Assert.False(Physics.Raycast(Origin3D + new Vector3(0f, 0f, -5f), Vector3.forward, out _, 10f));
            Assert.True(Physics.Raycast(Origin3D + new Vector3(0f, 6f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncFullRuns > fullBefore);

            // Control 2: child collider moved directly.
            fullBefore = PhysicsWorld.s_SyncFullRuns;
            child.transform.localPosition = new Vector3(4f, 0f, 0f);
            Assert.True(Physics.Raycast(Origin3D + new Vector3(4f, 6f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncFullRuns > fullBefore);

            // Control 3: teleported Rigidbody via Transform.
            fullBefore = PhysicsWorld.s_SyncFullRuns;
            bodyGo.transform.position = Origin3D + new Vector3(25f, 0f, 0f);
            Physics.SyncTransforms();
            Assert.True(PhysicsWorld.s_SyncFullRuns > fullBefore);
            Assert.True(Physics.Raycast(Origin3D + new Vector3(25f, 0f, -5f), Vector3.forward, out _, 10f));

            // Control 4: collider disabled and re-enabled (and dynamic mass-dirty on disable).
            col.enabled = false;
            Assert.False(Physics.Raycast(Origin3D + new Vector3(4f, 6f, -5f), Vector3.forward, out _, 10f));

            col.enabled = true;
            Assert.True(Physics.Raycast(Origin3D + new Vector3(4f, 6f, -5f), Vector3.forward, out _, 10f));

            // Dynamic body: disabling an offset child collider must mark mass dirty and trigger sync.
            var dynGo = MakeGo("SyncDyn3D", Origin3D + new Vector3(40f, 0f, 0f));
            var dynRb = dynGo.AddComponent<Rigidbody>();
            dynRb.useGravity = false;
            dynGo.AddComponent<BoxCollider>().size = Vector3.one;
            var offsetCol = dynGo.AddComponent<BoxCollider>();
            offsetCol.center = new Vector3(4f, 0f, 0f);
            offsetCol.size = Vector3.one;
            Physics.SyncTransforms();
            float comBefore = dynRb.centerOfMass.x;
            Assert.True(comBefore > 1.5f);
            fullBefore = PhysicsWorld.s_SyncFullRuns;
            offsetCol.enabled = false;
            Physics.SyncTransforms();
            Assert.True(PhysicsWorld.s_SyncFullRuns > fullBefore);
            Assert.InRange(dynRb.centerOfMass.x, -0.05f, 0.05f);

            // Control 5: GameObject SetActive toggle.
            child.SetActive(false);
            Assert.False(Physics.Raycast(Origin3D + new Vector3(4f, 6f, -5f), Vector3.forward, out _, 10f));

            child.SetActive(true);
            Assert.True(Physics.Raycast(Origin3D + new Vector3(4f, 6f, -5f), Vector3.forward, out _, 10f));

            // Control 6: reparenting moves child into new parent's frame.
            var newParent = MakeGo("SyncNewParent3D", Origin3D + new Vector3(-20f, 0f, 0f));
            fullBefore = PhysicsWorld.s_SyncFullRuns;
            child.transform.SetParent(newParent.transform, worldPositionStays: false);
            child.transform.localPosition = Vector3.zero;
            Assert.True(Physics.Raycast(Origin3D + new Vector3(-20f, 0f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncFullRuns > fullBefore);

            // Control 7: autoSyncTransforms = false does not sync transform edits until explicit SyncTransforms.
            Physics.autoSyncTransforms = false;
            newParent.transform.position = Origin3D + new Vector3(-35f, 0f, 0f);
            Assert.True(Physics.Raycast(Origin3D + new Vector3(-20f, 0f, -5f), Vector3.forward, out _, 10f));
            Physics.SyncTransforms();
            Assert.True(Physics.Raycast(Origin3D + new Vector3(-35f, 0f, -5f), Vector3.forward, out _, 10f));
        }

        [Fact]
        public void Physics2D_UnchangedSceneSkipsSync_AndAllControlsInvalidate()
        {
            var parent = MakeGo("SyncParent2D", Origin2D);
            var child = MakeGo("SyncChild2D", Vector3.zero);
            child.transform.SetParent(parent.transform, worldPositionStays: false);
            var col = child.AddComponent<BoxCollider2D>();
            col.size = Vector2.one;

            var bodyGo = MakeGo("SyncBody2D", Origin2D + new Vector2(10f, 0f));
            var rb = bodyGo.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Kinematic;
            bodyGo.AddComponent<BoxCollider2D>().size = Vector2.one;

            Physics2D.SyncTransforms();
            long full0 = Physics2DWorld.s_SyncFullRuns;
            long skip0 = Physics2DWorld.s_SyncSkippedRuns;

            // Unchanged scene skips repeated SyncTransforms and OverlapPoint autoSync queries.
            Physics2D.SyncTransforms();
            Physics2D.SyncTransforms();
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D));
            Assert.Equal(full0, Physics2DWorld.s_SyncFullRuns);
            Assert.True(Physics2DWorld.s_SyncSkippedRuns - skip0 >= 3);

            // Control 1: parent moved -> child collider moves with it.
            long fullBefore = Physics2DWorld.s_SyncFullRuns;
            parent.transform.position = (Vector3)(Origin2D + new Vector2(0f, 6f));
            Assert.Null(Physics2D.OverlapPoint(Origin2D));
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(0f, 6f)));
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);

            // Control 2: child collider moved directly.
            fullBefore = Physics2DWorld.s_SyncFullRuns;
            child.transform.localPosition = new Vector3(4f, 0f, 0f);
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(4f, 6f)));
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);

            // Control 3: teleported Rigidbody2D via Transform.
            fullBefore = Physics2DWorld.s_SyncFullRuns;
            bodyGo.transform.position = (Vector3)(Origin2D + new Vector2(25f, 0f));
            Physics2D.SyncTransforms();
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);
            Assert.NotNull(Physics2D.OverlapPoint(Origin2D + new Vector2(25f, 0f)));

            // Control 4: collider disabled and re-enabled (and dynamic mass-dirty on disable).
            col.enabled = false;
            Assert.Null(Physics2D.OverlapPoint(Origin2D + new Vector2(4f, 6f)));

            col.enabled = true;
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(4f, 6f)));

            var dynGo = MakeGo("SyncDyn2D", Origin2D + new Vector2(40f, 0f));
            var dynRb = dynGo.AddComponent<Rigidbody2D>();
            dynRb.gravityScale = 0f;
            dynGo.AddComponent<BoxCollider2D>().size = Vector2.one;
            var offsetCol = dynGo.AddComponent<BoxCollider2D>();
            offsetCol.offset = new Vector2(4f, 0f);
            offsetCol.size = Vector2.one;
            Physics2D.SyncTransforms();
            Assert.True(dynRb.centerOfMass.x > 1.5f);
            fullBefore = Physics2DWorld.s_SyncFullRuns;
            offsetCol.enabled = false;
            Physics2D.SyncTransforms();
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);
            Assert.InRange(dynRb.centerOfMass.x, -0.05f, 0.05f);

            // Control 5: GameObject layer change triggers refilter despite no transform move.
            fullBefore = Physics2DWorld.s_SyncFullRuns;
            child.layer = 7;
            Assert.Null(Physics2D.OverlapPoint(Origin2D + new Vector2(4f, 6f), 1 << 0));
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(4f, 6f), 1 << 7));
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);

            // Control 6: reparenting moves child into new parent's frame.
            var newParent = MakeGo("SyncNewParent2D", Origin2D + new Vector2(-20f, 0f));
            fullBefore = Physics2DWorld.s_SyncFullRuns;
            child.transform.SetParent(newParent.transform, worldPositionStays: false);
            child.transform.localPosition = Vector3.zero;
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(-20f, 0f), 1 << 7));
            Assert.True(Physics2DWorld.s_SyncFullRuns > fullBefore);

            // Control 7: autoSyncTransforms = false waits for explicit SyncTransforms.
            Physics2D.autoSyncTransforms = false;
            newParent.transform.position = (Vector3)(Origin2D + new Vector2(-35f, 0f));
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(-20f, 0f), 1 << 7));
            Physics2D.SyncTransforms();
            Assert.Equal(col, Physics2D.OverlapPoint(Origin2D + new Vector2(-35f, 0f), 1 << 7));

            // Subsequent Physics2D.Simulate with no changes skips sync on static scene.
            Physics2D.Simulate(Dt);
            long skipAfterSim = Physics2DWorld.s_SyncSkippedRuns;
            Physics2D.Simulate(Dt);
            Assert.True(Physics2DWorld.s_SyncSkippedRuns > skipAfterSim);
        }

        [Fact]
        public void Physics3D_UnrelatedCameraAndUiMovesSkipFullSync_AndPhysicsControlsSync()
        {
            var parent = MakeGo("IdleParent3D", Origin3D + new Vector3(0f, 30f, 0f));
            var child = MakeGo("IdleChild3D", Vector3.zero);
            child.transform.SetParent(parent.transform, worldPositionStays: false);
            child.AddComponent<BoxCollider>().size = Vector3.one;

            var kinGo = MakeGo("IdleKinBody3D", Origin3D + new Vector3(10f, 30f, 0f));
            var kinRb = kinGo.AddComponent<Rigidbody>();
            kinRb.isKinematic = true;
            kinGo.AddComponent<BoxCollider>().size = Vector3.one;

            var dynGo = MakeGo("IdleDynBody3D", Origin3D + new Vector3(20f, 30f, 0f));
            var dynRb = dynGo.AddComponent<Rigidbody>();
            dynRb.useGravity = false;
            dynGo.AddComponent<BoxCollider>().size = Vector3.one;

            var camGo = MakeGo("UnrelatedCam", new Vector3(0f, 5f, -20f));
            camGo.AddComponent<Camera>();
            var uiGo = new GameObject("UnrelatedUi", typeof(RectTransform));
            m_Made.Add(uiGo);
            var uiRect = (RectTransform)uiGo.transform;

            // Warm up watch tables and initial physics sync.
            Physics.SyncTransforms();

            long full0 = PhysicsWorld.s_SyncFullRuns;
            long skip0 = PhysicsWorld.s_SyncSkippedRuns;
            long prop0 = PhysicsWorld.s_SyncPropagateAllCalls;
            long push0 = PhysicsWorld.s_SyncNativeTransformPushes;
            long globalVer0 = Transform.GlobalChangeVersion;

            // Moving unrelated camera & UI RectTransform increments GlobalChangeVersion every frame,
            // yet must NOT trigger full physics sync, PropagateAll, or native body/collider pushes.
            for (int f = 1; f <= 5; f++)
            {
                camGo.transform.position = new Vector3(f * 0.5f, 5f, -20f);
                camGo.transform.rotation = Quaternion.Euler(0f, f * 3f, 0f);
                uiRect.anchoredPosition = new Vector2(f * 4f, -f * 2f);
                Physics.SyncTransforms();
                Assert.True(Physics.Raycast(Origin3D + new Vector3(0f, 30f, -5f), Vector3.forward, out _, 10f));
            }
            Assert.True(Transform.GlobalChangeVersion > globalVer0);
            Assert.Equal(full0, PhysicsWorld.s_SyncFullRuns);
            Assert.Equal(prop0, PhysicsWorld.s_SyncPropagateAllCalls);
            Assert.Equal(push0, PhysicsWorld.s_SyncNativeTransformPushes);
            Assert.True(PhysicsWorld.s_SyncSkippedRuns - skip0 >= 5);

            // Unrelated GameObject creation bumps TransformWorldNative.TopologyVersion, rebuilding
            // watch tables safely without triggering PropagateAll or pushing unchanged bodies.
            var transient = MakeGo("UnrelatedTransientProp", new Vector3(100f, 0f, 0f));
            transient.transform.position = new Vector3(101f, 0f, 0f);
            Physics.SyncTransforms();
            Assert.Equal(full0, PhysicsWorld.s_SyncFullRuns);
            Assert.Equal(prop0, PhysicsWorld.s_SyncPropagateAllCalls);
            Assert.Equal(push0, PhysicsWorld.s_SyncNativeTransformPushes);

            // Control 1: moving a static collider's parent hierarchy still syncs accurately to PhysX.
            parent.transform.position = Origin3D + new Vector3(0f, 42f, 0f);
            Assert.False(Physics.Raycast(Origin3D + new Vector3(0f, 30f, -5f), Vector3.forward, out _, 10f));
            Assert.True(Physics.Raycast(Origin3D + new Vector3(0f, 42f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncFullRuns > full0);
            Assert.True(PhysicsWorld.s_SyncPropagateAllCalls > prop0);
            Assert.True(PhysicsWorld.s_SyncNativeTransformPushes > push0);

            // Control 2: teleporting a kinematic Rigidbody syncs accurately.
            long pushBeforeKin = PhysicsWorld.s_SyncNativeTransformPushes;
            kinGo.transform.position = Origin3D + new Vector3(15f, 42f, 0f);
            Physics.SyncTransforms();
            Assert.True(Physics.Raycast(Origin3D + new Vector3(15f, 42f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncNativeTransformPushes > pushBeforeKin);

            // Control 3: teleporting a dynamic Rigidbody syncs accurately.
            long pushBeforeDyn = PhysicsWorld.s_SyncNativeTransformPushes;
            dynGo.transform.position = Origin3D + new Vector3(28f, 42f, 0f);
            Physics.SyncTransforms();
            Assert.True(Physics.Raycast(Origin3D + new Vector3(28f, 42f, -5f), Vector3.forward, out _, 10f));
            Assert.True(PhysicsWorld.s_SyncNativeTransformPushes > pushBeforeDyn);
        }
    }
}
