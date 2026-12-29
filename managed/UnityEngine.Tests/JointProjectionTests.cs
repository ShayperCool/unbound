using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Joint projection and the configurable joint's frame in world space, as the Unity 6000.0.71f1
    /// Editor has them (tests/projects/jointprojection): a heavy chain projected with a tight
    /// tolerance keeps its links in place where the chain without projection stretches by metres;
    /// configuredInWorldSpace takes the axes as world directions.
    /// </summary>
    public class JointProjectionTests : IDisposable
    {
        const float Dt = 0.02f;
        // Far from the origin, away from anything other tests leave in the default physics scene.
        static readonly Vector3 Origin = new Vector3(0f, 10f, 1300f);

        readonly List<GameObject> m_Made = new List<GameObject>();
        readonly Vector3 m_Gravity = Physics.gravity;
        readonly SimulationMode m_Mode = Physics.simulationMode;

        public JointProjectionTests()
        {
            Physics.simulationMode = SimulationMode.Script;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
        }

        public void Dispose()
        {
            foreach (var go in m_Made) Object.DestroyImmediate(go);
            Physics.gravity = m_Gravity;
            Physics.simulationMode = m_Mode;
        }

        Rigidbody Body(Vector3 at, float mass, bool kinematic = false)
        {
            var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
            m_Made.Add(go);
            go.transform.position = at;
            go.transform.localScale = new Vector3(0.6f, 0.2f, 0.2f);
            var body = go.AddComponent<Rigidbody>();
            body.mass = mass;
            body.isKinematic = kinematic;
            return body;
        }

        /// <summary>The probe's chain: a kinematic anchor and four links 1 m apart along +x, the
        /// last 200 times as heavy, hinged about z.</summary>
        Rigidbody[] Chain(Vector3 origin, Action<ConfigurableJoint> configure)
        {
            var bodies = new Rigidbody[5];
            bodies[0] = Body(origin, 1f, true);
            for (int i = 1; i < 5; i++)
            {
                bodies[i] = Body(origin + new Vector3(i, 0f, 0f), i == 4 ? 200f : 1f);
                var j = bodies[i].gameObject.AddComponent<ConfigurableJoint>();
                j.xMotion = j.yMotion = j.zMotion = ConfigurableJointMotion.Locked;
                j.angularYMotion = j.angularZMotion = ConfigurableJointMotion.Locked;
                j.angularXMotion = ConfigurableJointMotion.Free;
                j.axis = Vector3.forward;
                configure(j);
                j.connectedBody = bodies[i - 1];
                j.anchor = new Vector3(-0.5f, 0f, 0f);
            }
            return bodies;
        }

        [Fact]
        public void ATightlyProjectedChainKeepsItsLinksWhereAChainWithoutProjectionStretches()
        {
            var loose = Chain(Origin, j => j.projectionMode = JointProjectionMode.None);
            var tight = Chain(Origin + new Vector3(0f, 0f, 5f), j =>
            {
                j.projectionMode = JointProjectionMode.PositionAndRotation;
                j.projectionDistance = 0.01f;
                j.projectionAngle = 5f;
            });
            for (int i = 0; i < 50; i++) Physics.Simulate(Dt);
            // The Editor at step 50: 1.006 m between the last two links with the tight projection;
            // without projection the strained chain is chaotic (2.243 m in the Editor), only
            // clearly longer is asserted.
            float looseGap = Vector3.Distance(loose[3].position, loose[4].position);
            float tightGap = Vector3.Distance(tight[3].position, tight[4].position);
            Assert.True(Mathf.Abs(tightGap - 1.006f) < 0.01f, $"with projection {tightGap}");
            Assert.True(looseGap > tightGap + 0.05f, $"without projection {looseGap}, with {tightGap}");
        }

        [Theory]
        [InlineData(false, false)]
        [InlineData(true, false)]
        [InlineData(false, true)]
        [InlineData(true, true)]
        public void ConfiguredInWorldSpaceTakesTheAxesAsWorldDirections(bool world, bool axisZ)
        {
            // A body turned 90 degrees about y, free to move 0.3 m along the joint's x axis, pushed
            // along world x and z: the Editor's body ends 0.3 m along the axis turned with the body
            // (axis x: world z; axis z: world x) or, in world space, along the axis itself
            // (frame/local, frame/world, frame/localaxis, frame/worldaxis).
            var at = Origin + new Vector3(0f, 0f, 10f + (world ? 5f : 0f) + (axisZ ? 10f : 0f));
            var anchor = Body(at, 1f, true);
            var body = Body(at + Vector3.right, 2f);
            body.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
            var j = body.gameObject.AddComponent<ConfigurableJoint>();
            j.connectedBody = anchor;
            j.anchor = Vector3.zero;
            j.axis = axisZ ? Vector3.forward : Vector3.right;
            j.secondaryAxis = Vector3.up;
            j.xMotion = ConfigurableJointMotion.Limited;
            j.yMotion = j.zMotion = ConfigurableJointMotion.Locked;
            j.angularXMotion = ConfigurableJointMotion.Free;
            j.angularYMotion = j.angularZMotion = ConfigurableJointMotion.Locked;
            j.linearLimit = new SoftJointLimit { limit = 0.3f };
            j.configuredInWorldSpace = world;
            body.linearVelocity = new Vector3(2f, 1f, 0.5f);
            body.angularVelocity = new Vector3(0f, 0f, 3f);
            for (int i = 0; i < 50; i++) Physics.Simulate(Dt);
            var moved = body.position - (at + Vector3.right);
            // The limit is reached on the side the push takes it to.
            var direction = world ? j.axis : Quaternion.Euler(0f, 90f, 0f) * j.axis;
            var expected = 0.3f * Mathf.Sign(Vector3.Dot(new Vector3(2f, 1f, 0.5f), direction)) * direction;
            Assert.True((moved - expected).magnitude < 2e-3f, $"moved {moved}, expected {expected}");
        }

        [Fact]
        public void ConfigurableAndCharacterJointLimitSettersClampToUnityBounds()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var go = new GameObject("joint-limits");
                m_Made.Add(go);
                var cj = go.AddComponent<ConfigurableJoint>();

                // High cannot drop below current low (0), and low cannot exceed current high.
                cj.highAngularXLimit = new SoftJointLimit { limit = -10f };
                Assert.Equal(0f, cj.highAngularXLimit.limit);
                cj.lowAngularXLimit = new SoftJointLimit { limit = -20f };
                Assert.Equal(-20f, cj.lowAngularXLimit.limit);
                cj.highAngularXLimit = new SoftJointLimit { limit = -10f };
                Assert.Equal(-10f, cj.highAngularXLimit.limit);
                cj.lowAngularXLimit = new SoftJointLimit { limit = 15f };
                Assert.Equal(-10f, cj.lowAngularXLimit.limit);

                // Twist limits stay within [-177, 177].
                cj.highAngularXLimit = new SoftJointLimit { limit = 320f };
                cj.lowAngularXLimit = new SoftJointLimit { limit = -320f };
                Assert.Equal(-177f, cj.lowAngularXLimit.limit);
                Assert.Equal(177f, cj.highAngularXLimit.limit);

                // Swing limits preserve 0 and clamp non-zero values to [3, 177].
                cj.angularYLimit = new SoftJointLimit { limit = 0f };
                Assert.Equal(0f, cj.angularYLimit.limit);
                cj.angularYLimit = new SoftJointLimit { limit = -10f };
                Assert.Equal(3f, cj.angularYLimit.limit);
                cj.angularYLimit = new SoftJointLimit { limit = 0.5f };
                Assert.Equal(3f, cj.angularYLimit.limit);
                cj.angularYLimit = new SoftJointLimit { limit = 200f };
                Assert.Equal(177f, cj.angularYLimit.limit);
                cj.angularZLimit = new SoftJointLimit { limit = -5f };
                Assert.Equal(3f, cj.angularZLimit.limit);
                cj.angularZLimit = new SoftJointLimit { limit = 180f };
                Assert.Equal(177f, cj.angularZLimit.limit);

                // Linear limit preserves 0 and clamps non-zero values to >= 0.001.
                cj.linearLimit = new SoftJointLimit { limit = 0f };
                Assert.Equal(0f, cj.linearLimit.limit);
                cj.linearLimit = new SoftJointLimit { limit = -5f };
                Assert.Equal(0.001f, cj.linearLimit.limit);
                cj.linearLimit = new SoftJointLimit { limit = 0.0001f };
                Assert.Equal(0.001f, cj.linearLimit.limit);
                cj.linearLimit = new SoftJointLimit { limit = 0.5f };
                Assert.Equal(0.5f, cj.linearLimit.limit);

                // CharacterJoint twist limits obey the same [-177, 177] ordering clamp.
                var ch = go.AddComponent<CharacterJoint>();
                ch.lowTwistLimit = new SoftJointLimit { limit = -300f };
                ch.highTwistLimit = new SoftJointLimit { limit = 300f };
                Assert.Equal(-177f, ch.lowTwistLimit.limit);
                Assert.Equal(177f, ch.highTwistLimit.limit);
                ch.highTwistLimit = new SoftJointLimit { limit = -200f };
                Assert.Equal(-177f, ch.highTwistLimit.limit);
            }

            // Control: unmeasured release families keep unclamped setter values.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var go = new GameObject("joint-limits-unmeasured");
                m_Made.Add(go);
                var cj = go.AddComponent<ConfigurableJoint>();
                cj.highAngularXLimit = new SoftJointLimit { limit = -10f };
                Assert.Equal(-10f, cj.highAngularXLimit.limit);
                cj.angularYLimit = new SoftJointLimit { limit = 200f };
                Assert.Equal(200f, cj.angularYLimit.limit);
            }
        }

        [Fact]
        public void ConfigurableJoint_LimitedAngularXWithEqualLimitsLocksTwistRigidly()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            Rigidbody MakeTwister(Vector3 offset, float low, float high, ConfigurableJointMotion motion)
            {
                var anchor = Body(Origin + offset, 1f, kinematic: true);
                var child = Body(Origin + offset + new Vector3(0f, -0.5f, 0f), 1f);
                child.useGravity = false;
                var j = child.gameObject.AddComponent<ConfigurableJoint>();
                j.connectedBody = anchor;
                j.xMotion = j.yMotion = j.zMotion = ConfigurableJointMotion.Locked;
                j.angularYMotion = j.angularZMotion = ConfigurableJointMotion.Locked;
                j.angularXMotion = motion;
                if (high > j.highAngularXLimit.limit)
                {
                    j.highAngularXLimit = new SoftJointLimit { limit = high };
                    j.lowAngularXLimit = new SoftJointLimit { limit = low };
                }
                else
                {
                    j.lowAngularXLimit = new SoftJointLimit { limit = low };
                    j.highAngularXLimit = new SoftJointLimit { limit = high };
                }
                Assert.Equal(low, j.lowAngularXLimit.limit);
                Assert.Equal(high, j.highAngularXLimit.limit);
                return child;
            }

            // Equal zero limits under a strong twist impulse remain locked at 0 (matches Unity 6000.0.71f1).
            var zeroEqual = MakeTwister(new Vector3(0f, 0f, 40f), 0f, 0f, ConfigurableJointMotion.Limited);
            var lockedRef = MakeTwister(new Vector3(5f, 0f, 40f), 0f, 0f, ConfigurableJointMotion.Locked);
            // Equal non-zero limits (30, 30) also lock at 0 rather than snapping to 30.
            var thirtyEqual = MakeTwister(new Vector3(10f, 0f, 40f), 30f, 30f, ConfigurableJointMotion.Limited);
            // Control: non-equal limits (29, 30) stay limited and snap into the [-30, -29] window.
            var nonEqual = MakeTwister(new Vector3(15f, 0f, 40f), 29f, 30f, ConfigurableJointMotion.Limited);

            zeroEqual.AddTorque(new Vector3(50f, 0f, 0f), ForceMode.Impulse);
            lockedRef.AddTorque(new Vector3(50f, 0f, 0f), ForceMode.Impulse);

            for (int i = 0; i < 10; i++) Physics.Simulate(Dt);

            Assert.InRange(Mathf.Abs(zeroEqual.rotation.x), 0f, 1e-4f);
            Assert.InRange(Mathf.Abs(zeroEqual.angularVelocity.x), 0f, 1e-3f);
            Assert.InRange(Mathf.Abs(lockedRef.rotation.x), 0f, 1e-4f);
            Assert.InRange(Mathf.Abs(thirtyEqual.rotation.x), 0f, 1e-4f);
            Assert.InRange(Mathf.Abs(thirtyEqual.angularVelocity.x), 0f, 1e-3f);
            // Control must have rotated to ~-29 deg (qx ~ -0.2504).
            Assert.InRange(nonEqual.rotation.x, -0.27f, -0.23f);
        }
    }
}
