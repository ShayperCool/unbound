using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Parity regression tests for WheelCollider lifecycle reset, sprung mass recalculation,
    /// layer override masks, and disabled-wheel flags (verified against Unity 6000.0.71f1).
    /// </summary>
    public class WheelColliderParityTests : IDisposable
    {
        const float Dt = 0.02f;
        readonly List<GameObject> m_Made = new List<GameObject>();

        public WheelColliderParityTests()
        {
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.queriesHitTriggers = true;
            Physics.autoSyncTransforms = true;
            for (int i = 0; i < 32; i++)
            for (int j = 0; j < 32; j++)
                Physics.IgnoreLayerCollision(i, j, false);
            Physics.simulationMode = SimulationMode.Script;
        }

        public void Dispose()
        {
            foreach (var go in m_Made)
                if (go != null) Object.DestroyImmediate(go);
            Physics.Simulate(Dt);
            for (int i = 0; i < 32; i++)
            for (int j = 0; j < 32; j++)
                Physics.IgnoreLayerCollision(i, j, false);
        }

        GameObject Make(string name, Vector3 position)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            m_Made.Add(go);
            return go;
        }

        GameObject MakeGround(int layer = 0)
        {
            var ground = Make("ground", new Vector3(0f, -0.5f, 0f));
            ground.layer = layer;
            var box = ground.AddComponent<BoxCollider>();
            box.size = new Vector3(100f, 1f, 100f);
            return ground;
        }

        static WheelCollider AddWheel(GameObject parent, string name, Vector3 localPos, bool active = true)
        {
            var go = new GameObject(name);
            go.transform.SetParent(parent.transform, false);
            go.transform.localPosition = localPos;
            if (!active) go.SetActive(false);
            var wc = go.AddComponent<WheelCollider>();
            wc.radius = 0.5f;
            wc.suspensionDistance = 0.3f;
            wc.suspensionSpring = new JointSpring { spring = 35000f, damper = 4500f, targetPosition = 0.5f };
            return wc;
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void DisablingAllWheelsAndReenablingAtSmallTimestepResetsVehicleToRestState(bool toggleGameObject)
        {
            MakeGround();
            var body = Make("vehicle", new Vector3(0f, 0.7f, 0f));
            var rb = body.AddComponent<Rigidbody>();
            rb.mass = 1000f;
            var chassis = body.AddComponent<BoxCollider>();
            chassis.size = new Vector3(1f, 0.4f, 2f);
            chassis.center = new Vector3(0f, 0.5f, 0f);
            var w = AddWheel(body, "wheel", Vector3.zero);
            w.motorTorque = 200f;

            for (int i = 0; i < 20; i++) Physics.Simulate(Dt);
            Assert.True(w.isGrounded);

            // Impart velocity and move the body before toggling its sole wheel off and back on.
            rb.linearVelocity = new Vector3(0f, 2.5f, 4f);
            rb.angularVelocity = new Vector3(0.5f, 0f, 0f);
            body.transform.position = new Vector3(0f, 0.65f, 0f);
            Physics.SyncTransforms();

            if (toggleGameObject)
            {
                w.gameObject.SetActive(false);
                w.gameObject.SetActive(true);
            }
            else
            {
                w.enabled = false;
                w.enabled = true;
            }

            // Rebuilding from 0 -> 1 active wheels puts the vehicle back in rest state immediately.
            Assert.Equal(Vector3.zero, rb.linearVelocity);
            Assert.Equal(Vector3.zero, rb.angularVelocity);

            // Stepping at a small timestep (e.g. slow-mo) must not produce a stale-jounce damper spike.
            Physics.Simulate(0.004f);
            Assert.True(w.GetGroundHit(out var hit));
            Assert.True(hit.force > 0f && hit.force < 20000f, $"Unexpected suspension force: {hit.force}");

            // Control: with a second active wheel keeping the vehicle alive, disabling and
            // re-enabling one wheel preserves the body's velocity and does not redistribute sprung mass.
            var body2 = Make("vehicle_two_wheels", new Vector3(10f, 0.7f, 0f));
            var rb2 = body2.AddComponent<Rigidbody>();
            rb2.mass = 100f;
            var chassis2 = body2.AddComponent<BoxCollider>();
            chassis2.size = new Vector3(1f, 0.4f, 2f);
            chassis2.center = new Vector3(0f, 0.5f, 0f);
            var w0 = AddWheel(body2, "w0", new Vector3(0f, 0f, 1f));
            var w1 = AddWheel(body2, "w1", new Vector3(0f, 0f, -1f));
            for (int i = 0; i < 10; i++) Physics.Simulate(Dt);

            Assert.Equal(50f, w0.sprungMass, 2);
            rb2.linearVelocity = new Vector3(0f, 0f, 3f);
            if (toggleGameObject) w1.gameObject.SetActive(false);
            else w1.enabled = false;

            Assert.Equal(3f, rb2.linearVelocity.z, 3);
            Assert.Equal(50f, w0.sprungMass, 2);
            Assert.Equal(0f, w1.sprungMass, 3);

            if (toggleGameObject) w1.gameObject.SetActive(true);
            else w1.enabled = true;
            Assert.Equal(3f, rb2.linearVelocity.z, 3);
        }

        [Fact]
        public void ActivatingNewWheelComputesSprungMassesImmediatelyAndResetsExistingWheelInputs()
        {
            MakeGround();
            var body = Make("vehicle_add", new Vector3(0f, 0.7f, 0f));
            var rb = body.AddComponent<Rigidbody>();
            rb.mass = 100f;
            var chassis = body.AddComponent<BoxCollider>();
            chassis.size = new Vector3(1f, 0.4f, 2f);
            chassis.center = new Vector3(0f, 0.5f, 0f);
            var w0 = AddWheel(body, "w0", new Vector3(0f, 0f, 1f), active: true);
            var w1 = AddWheel(body, "w1", new Vector3(0f, 0f, -1f), active: false);
            w0.motorTorque = 250f;
            w0.steerAngle = 15f;

            for (int i = 0; i < 5; i++) Physics.Simulate(Dt);
            Assert.Equal(100f, w0.sprungMass, 2);
            rb.linearVelocity = new Vector3(0f, 0f, 5f);

            // Bringing in a wheel not previously in the vehicle rebuilds to rest state and shares
            // sprung masses immediately, before the next physics step.
            w1.gameObject.SetActive(true);
            Assert.Equal(50f, w0.sprungMass, 2);
            Assert.Equal(50f, w1.sprungMass, 2);
            Assert.Equal(Vector3.zero, rb.linearVelocity);
            Assert.Equal(0f, w0.motorTorque, 4);
            Assert.Equal(0f, w0.steerAngle, 4);

            // Control: disabling a wheel leaves the remaining wheel's sprung mass unchanged.
            w1.enabled = false;
            Assert.Equal(50f, w0.sprungMass, 2);
            Assert.Equal(0f, w1.sprungMass, 4);
        }

        [Fact]
        public void WheelColliderRaycastAppliesIncludeAndExcludeLayerOverrides()
        {
            const int groundLayer = 8;
            const int bodyLayer = 9;
            const int wheelLayer = 10;

            MakeGround(layer: groundLayer);
            var body = Make("vehicle_layers", new Vector3(0f, 0.65f, 0f));
            body.layer = bodyLayer;
            var rb = body.AddComponent<Rigidbody>();
            rb.mass = 100f;
            rb.useGravity = false;
            var chassis = body.AddComponent<BoxCollider>();
            chassis.size = new Vector3(1f, 0.4f, 2f);
            chassis.center = new Vector3(0f, 0.5f, 0f);
            var w = AddWheel(body, "wheel", Vector3.zero);
            w.gameObject.layer = wheelLayer;

            bool CheckGrounded()
            {
                body.transform.position = new Vector3(0f, 0.65f, 0f);
                body.transform.rotation = Quaternion.identity;
                rb.linearVelocity = Vector3.zero;
                rb.angularVelocity = Vector3.zero;
                Physics.SyncTransforms();
                Physics.Simulate(Dt);
                return w.isGrounded;
            }

            // Baseline: layers collide.
            Assert.True(CheckGrounded());

            // Wheel excludeLayers suppresses hit.
            w.excludeLayers = 1 << groundLayer;
            Assert.False(CheckGrounded());
            w.excludeLayers = 0;

            // Rigidbody excludeLayers suppresses hit.
            rb.excludeLayers = 1 << groundLayer;
            Assert.False(CheckGrounded());
            rb.excludeLayers = 0;

            // Control: base collision matrix row is the Rigidbody's layer, not the wheel's layer.
            Physics.IgnoreLayerCollision(groundLayer, wheelLayer, true);
            Assert.True(CheckGrounded());
            Physics.IgnoreLayerCollision(groundLayer, wheelLayer, false);

            // Ignoring ground vs body suppresses hit; wheel.includeLayers restores it.
            Physics.IgnoreLayerCollision(groundLayer, bodyLayer, true);
            Assert.False(CheckGrounded());

            w.includeLayers = 1 << groundLayer;
            Assert.True(CheckGrounded());
            w.includeLayers = 0;

            // Rigidbody.includeLayers also restores the hit over an ignored layer pair.
            rb.includeLayers = 1 << groundLayer;
            Assert.True(CheckGrounded());
            rb.includeLayers = 0;
            Physics.IgnoreLayerCollision(groundLayer, bodyLayer, false);

            // Control: detectCollisions = false does not suppress WheelCollider suspension rays.
            rb.detectCollisions = false;
            Assert.True(CheckGrounded());
        }

        [Fact]
        public void DisabledWheelExpansionLimitedFlagDoesNotAffectActiveWheels()
        {
            MakeGround();

            (Rigidbody rb, WheelCollider w0, WheelCollider w1) SpawnPair(float x, bool limitedOnDisabled, bool limitedOnActive)
            {
                var body = Make("v_" + x, new Vector3(x, 0.7f, 0f));
                var rb = body.AddComponent<Rigidbody>();
                rb.mass = 100f;
                rb.useGravity = false;
                var chassis = body.AddComponent<BoxCollider>();
                chassis.size = new Vector3(1f, 0.4f, 2f);
                chassis.center = new Vector3(0f, 0.5f, 0f);
                var w0 = AddWheel(body, "w0", Vector3.zero);
                w0.suspensionDistance = 0.6f;
                w0.suspensionSpring = new JointSpring { spring = 100f, damper = 10f, targetPosition = 0.5f };
                w0.suspensionExpansionLimited = limitedOnActive;
                var w1 = AddWheel(body, "w1", new Vector3(0f, 0f, -1f));
                w1.suspensionDistance = 0.6f;
                w1.suspensionSpring = new JointSpring { spring = 100f, damper = 10f, targetPosition = 0.5f };
                w1.suspensionExpansionLimited = limitedOnDisabled;
                return (rb, w0, w1);
            }

            var plain = SpawnPair(0f, limitedOnDisabled: false, limitedOnActive: false);
            var disabledFlag = SpawnPair(10f, limitedOnDisabled: true, limitedOnActive: false);
            var activeFlag = SpawnPair(20f, limitedOnDisabled: false, limitedOnActive: true);

            // Step once compressed (jounce > 0), then disable w1 and pull the body upward into
            // droop while still within raycast reach (jounce <= 0, rapid expansion).
            Physics.Simulate(Dt);
            plain.w1.enabled = false;
            disabledFlag.w1.enabled = false;
            activeFlag.w1.enabled = false;

            plain.rb.transform.position = new Vector3(0f, 0.95f, 0f);
            disabledFlag.rb.transform.position = new Vector3(10f, 0.95f, 0f);
            activeFlag.rb.transform.position = new Vector3(20f, 0.95f, 0f);
            Physics.SyncTransforms();

            Physics.Simulate(Dt);

            // Disabled w1's flag must not carry over to active w0, whereas active w0's own flag
            // limits expansion velocity so w0 leaves the ground on this step.
            Assert.True(plain.w0.isGrounded);
            Assert.True(disabledFlag.w0.isGrounded);
            Assert.False(activeFlag.w0.isGrounded);
        }
    }
}
