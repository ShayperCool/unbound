using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.SceneManagement;
using PL = UnityEngine.PlayerLoop;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>Verifies strict 0.0 B/f steady-state managed allocations in 3D PhysicsFixedUpdate
    /// across 32-body and 128-body/ragdoll continuous contact &amp; trigger storms, validates
    /// Physics.reuseCollisionCallbacks semantics (true vs false, mid-delivery toggles, GetContact /
    /// GetContacts vs .contacts), and verifies domain-reload pool cleanup.</summary>
    [Collection("Frames")]
    public sealed class Physics3DZeroAllocTests : IDisposable
    {
        const float Dt = 0.02f;
        readonly ITestOutputHelper m_Output;
        readonly List<GameObject> m_Made = new List<GameObject>();
        readonly bool m_PrevReuse;
        readonly bool m_PrevInvoke;
        readonly SimulationMode m_PrevSimMode;
        readonly Vector3 m_PrevGravity;
        readonly bool m_PrevAutoSync;

        public Physics3DZeroAllocTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_PrevReuse = Physics.reuseCollisionCallbacks;
            m_PrevInvoke = Physics.invokeCollisionCallbacks;
            m_PrevSimMode = Physics.simulationMode;
            m_PrevGravity = Physics.gravity;
            m_PrevAutoSync = Physics.autoSyncTransforms;

            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.autoSyncTransforms = false;
            Physics.invokeCollisionCallbacks = true;
            Physics.simulationMode = SimulationMode.Script;
        }

        public void Dispose()
        {
            for (int i = 0; i < m_Made.Count; i++)
                if (m_Made[i] != null) Object.DestroyImmediate(m_Made[i]);
            m_Made.Clear();
            Physics.simulationMode = SimulationMode.Script;
            Physics.Simulate(Dt);
            Physics.reuseCollisionCallbacks = m_PrevReuse;
            Physics.invokeCollisionCallbacks = m_PrevInvoke;
            Physics.simulationMode = m_PrevSimMode;
            Physics.gravity = m_PrevGravity;
            Physics.autoSyncTransforms = m_PrevAutoSync;
        }

        GameObject Make(string name, Vector3 position)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            m_Made.Add(go);
            return go;
        }

        public sealed class StormListener : MonoBehaviour
        {
            internal int CollisionEnterCount;
            internal int CollisionStayCount;
            internal int CollisionExitCount;
            internal int TriggerEnterCount;
            internal int TriggerStayCount;
            internal int TriggerExitCount;
            internal float ContactChecksum;

            readonly ContactPoint[] m_ContactArray = new ContactPoint[16];
            readonly List<ContactPoint> m_ContactList = new List<ContactPoint>(16);

            internal void ResetCounters()
            {
                CollisionEnterCount = 0;
                CollisionStayCount = 0;
                CollisionExitCount = 0;
                TriggerEnterCount = 0;
                TriggerStayCount = 0;
                TriggerExitCount = 0;
                ContactChecksum = 0f;
            }

            void OnCollisionEnter(Collision collision)
            {
                CollisionEnterCount++;
                int count = collision.contactCount;
                for (int i = 0; i < count; i++)
                {
                    var cp = collision.GetContact(i);
                    ContactChecksum += cp.point.y + cp.normal.y + cp.separation;
                }
                int nArr = collision.GetContacts(m_ContactArray);
                int nList = collision.GetContacts(m_ContactList);
                ContactChecksum += nArr + nList + collision.impulse.y + collision.relativeVelocity.y;
                if (collision.collider != null) ContactChecksum += 1f;
                if (collision.rigidbody != null) ContactChecksum += 1f;
            }

            void OnCollisionStay(Collision collision)
            {
                CollisionStayCount++;
                int count = collision.contactCount;
                if (count > 0)
                {
                    var cp = collision.GetContact(0);
                    ContactChecksum += cp.normal.y;
                }
                int nArr = collision.GetContacts(m_ContactArray);
                ContactChecksum += nArr;
            }

            void OnCollisionExit(Collision collision)
            {
                CollisionExitCount++;
                ContactChecksum += collision.contactCount + collision.relativeVelocity.x;
            }

            void OnTriggerEnter(Collider other)
            {
                TriggerEnterCount++;
                if (other != null) ContactChecksum += 1f;
            }

            void OnTriggerStay(Collider other)
            {
                TriggerStayCount++;
                if (other != null) ContactChecksum += 1f;
            }

            void OnTriggerExit(Collider other)
            {
                TriggerExitCount++;
                if (other != null) ContactChecksum += 1f;
            }
        }

        public sealed class SecondaryStormListener : MonoBehaviour
        {
            internal int EnterCount;
            internal int StayCount;
            internal int ExitCount;
            internal int TriggerCount;

            void OnCollisionEnter(Collision c) => EnterCount += c.contactCount >= 0 ? 1 : 0;
            void OnCollisionStay(Collision c) => StayCount += c.contactCount >= 0 ? 1 : 0;
            void OnCollisionExit(Collision c) => ExitCount++;
            void OnTriggerEnter(Collider other) => TriggerCount++;
            void OnTriggerStay(Collider other) => TriggerCount++;
            void OnTriggerExit(Collider other) => TriggerCount++;
        }

        sealed class StormScene
        {
            public readonly List<StormListener> Listeners = new List<StormListener>();
            public readonly List<Rigidbody> DynamicBodies = new List<Rigidbody>();
            public Rigidbody Agitator;
            public Vector3 AgitatorBasePos;
        }

        StormScene BuildStormScene(int bodyCount, bool includeRagdolls)
        {
            var scene = new StormScene();
            var origin = Vector3.zero;

            void AddWall(string name, Vector3 pos, Vector3 size)
            {
                var w = Make(name, origin + pos);
                var box = w.AddComponent<BoxCollider>();
                box.size = size;
                scene.Listeners.Add(w.AddComponent<StormListener>());
            }

            AddWall("Floor", new Vector3(0f, -0.5f, 0f), new Vector3(12f, 1f, 12f));
            AddWall("WallN", new Vector3(0f, 3f, 5.5f), new Vector3(12f, 8f, 1f));
            AddWall("WallS", new Vector3(0f, 3f, -5.5f), new Vector3(12f, 8f, 1f));
            AddWall("WallE", new Vector3(5.5f, 3f, 0f), new Vector3(1f, 8f, 12f));
            AddWall("WallW", new Vector3(-5.5f, 3f, 0f), new Vector3(1f, 8f, 12f));

            // Kinematic agitator sweeping inside the pile so contacts & triggers constantly enter/stay/exit.
            var agitatorGo = Make("Agitator", origin + new Vector3(0f, 0.7f, 0f));
            var agitatorCol = agitatorGo.AddComponent<BoxCollider>();
            agitatorCol.size = new Vector3(7f, 0.6f, 0.8f);
            var agitatorRb = agitatorGo.AddComponent<Rigidbody>();
            agitatorRb.isKinematic = true;
            scene.Listeners.Add(agitatorGo.AddComponent<StormListener>());
            agitatorGo.AddComponent<SecondaryStormListener>();
            scene.Agitator = agitatorRb;
            scene.AgitatorBasePos = agitatorGo.transform.position;

            // Overlapping trigger volumes covering parts of the arena.
            for (int t = 0; t < 4; t++)
            {
                float sx = (t % 2 == 0) ? -1.8f : 1.8f;
                float sz = (t < 2) ? -1.8f : 1.8f;
                var trig = Make($"Trigger_{t}", origin + new Vector3(sx, 1.2f, sz));
                var tc = trig.AddComponent<BoxCollider>();
                tc.size = new Vector3(3.4f, 2.2f, 3.4f);
                tc.isTrigger = true;
                scene.Listeners.Add(trig.AddComponent<StormListener>());
                if (t == 0) trig.AddComponent<SecondaryStormListener>();
            }

            int created = 0;
            if (includeRagdolls)
            {
                // 16 4-segment jointed ragdoll chains = 64 rigidbodies connected via HingeJoints.
                int ragdollCount = Math.Min(16, bodyCount / 4);
                for (int r = 0; r < ragdollCount; r++)
                {
                    int gx = r % 4;
                    int gz = r / 4;
                    var basePos = origin + new Vector3((gx - 1.5f) * 1.9f, 1.2f + (r % 2) * 0.8f, (gz - 1.5f) * 1.9f);
                    Rigidbody prevRb = null;
                    for (int seg = 0; seg < 4; seg++)
                    {
                        var limb = Make($"Ragdoll_{r}_{seg}", basePos + new Vector3(0f, seg * 0.72f, 0f));
                        var col = limb.AddComponent<CapsuleCollider>();
                        col.radius = 0.22f;
                        col.height = 0.7f;
                        var rb = limb.AddComponent<Rigidbody>();
                        rb.sleepThreshold = 0f;
                        rb.mass = 1.2f;
                        scene.Listeners.Add(limb.AddComponent<StormListener>());
                        if (seg == 0) limb.AddComponent<SecondaryStormListener>();
                        if (prevRb != null)
                        {
                            var joint = limb.AddComponent<HingeJoint>();
                            joint.connectedBody = prevRb;
                            joint.anchor = new Vector3(0f, -0.35f, 0f);
                            joint.axis = Vector3.right;
                            joint.useLimits = true;
                            joint.limits = new JointLimits { min = -65f, max = 65f };
                        }
                        scene.DynamicBodies.Add(rb);
                        prevRb = rb;
                        created++;
                    }
                }
            }

            int remaining = bodyCount - created;
            for (int i = 0; i < remaining; i++)
            {
                int colIdx = i % 8;
                int rowIdx = (i / 8) % 8;
                int layerIdx = i / 64;
                var pos = origin + new Vector3(
                    (colIdx - 3.5f) * 0.95f,
                    0.8f + layerIdx * 1.1f + (i % 3) * 0.35f,
                    (rowIdx - 3.5f) * 0.95f);
                var go = Make($"Body_{i}", pos);
                if (i % 5 == 0)
                {
                    var child = Make($"Body_{i}_Child", pos + new Vector3(0.25f, 0f, 0f));
                    child.transform.SetParent(go.transform, true);
                    var cc = child.AddComponent<BoxCollider>();
                    cc.size = new Vector3(0.55f, 0.55f, 0.55f);
                    scene.Listeners.Add(child.AddComponent<StormListener>());
                }
                else if (i % 2 == 0)
                {
                    var bc = go.AddComponent<BoxCollider>();
                    bc.size = new Vector3(0.7f, 0.7f, 0.7f);
                }
                else
                {
                    var sc = go.AddComponent<SphereCollider>();
                    sc.radius = 0.38f;
                }
                var rb = go.AddComponent<Rigidbody>();
                rb.sleepThreshold = 0f;
                scene.Listeners.Add(go.AddComponent<StormListener>());
                if (i % 7 == 0) go.AddComponent<SecondaryStormListener>();
                scene.DynamicBodies.Add(rb);
            }

            return scene;
        }

        static void MoveAgitator(StormScene scene, int frameIndex)
        {
            float t = frameIndex * Dt * 3.5f;
            var targetPos = scene.AgitatorBasePos + new Vector3(Mathf.Sin(t) * 1.8f, Mathf.Abs(Mathf.Cos(t * 0.7f)) * 0.6f, Mathf.Cos(t * 0.5f) * 1.8f);
            var targetRot = Quaternion.Euler(0f, frameIndex * 6f, 0f);
            scene.Agitator.MovePosition(targetPos);
            scene.Agitator.MoveRotation(targetRot);
        }

        [Theory]
        [InlineData(32, false, false)]
        [InlineData(128, true, false)]
        [InlineData(128, true, true)]
        public void StormContinuousContactsAndTriggers_AllocatesStrictlyZeroBytesInSteadyState(
            int bodyCount, bool ragdolls, bool subscribeContactEvent)
        {
            // Start from freshly cleared pools so every case validates its own steady-state warmup.
            PhysicsWorld.ClearDomainCaches();
            Physics.reuseCollisionCallbacks = true;
            var scene = BuildStormScene(bodyCount, ragdolls);

            int contactEventHeaders = 0;
            Physics.ContactEventDelegate handler = (_, headers) =>
            {
                contactEventHeaders += headers.Length;
            };
            if (subscribeContactEvent) Physics.ContactEvent += handler;

            try
            {
                // Warm up through >=2 full cycles of the slowest agitator wave (cos(0.5t), period ~180 frames)
                // so the chaotic 128-body/ragdoll pile settles and pools reach peak concurrency across CPU/libm
                // trajectories. Allow up to 4 consecutive 200-frame windows (retrying only if <= 6 sparse
                // high-water frames allocated, never masking steady per-frame allocations) and require strict
                // 0 B / 0 GC across a full 200-frame storm window.
                const int WarmupFrames = 360;
                const int MeasureFrames = 200;
                const int MaxMeasureWindows = 4;
                const int MaxRecordedAllocSamples = 12;

                int frameCursor = 0;
                for (int f = 0; f < WarmupFrames; f++)
                {
                    MoveAgitator(scene, frameCursor++);
                    Physics.Simulate(Dt);
                }

                long allocDelta = 0;
                long elapsedTicks = 0;
                int gc0 = 0, gc1 = 0, gc2 = 0;
                int windowUsed = 0;
                int lastAllocatingFrames = 0;
                var allocSamples = new (int Frame, long Bytes)[MaxRecordedAllocSamples];
                int lastAllocSampleCount = 0;

                for (int window = 0; window < MaxMeasureWindows; window++)
                {
                    windowUsed = window;
                    for (int i = 0; i < scene.Listeners.Count; i++)
                        scene.Listeners[i].ResetCounters();
                    contactEventHeaders = 0;

                    EmptyAllocationContext();
                    int gc0Before = GC.CollectionCount(0);
                    int gc1Before = GC.CollectionCount(1);
                    int gc2Before = GC.CollectionCount(2);
                    long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                    long t0 = Stopwatch.GetTimestamp();

                    int allocatingFrames = 0;
                    int sampleCount = 0;
                    for (int f = 0; f < MeasureFrames; f++)
                    {
                        int simFrame = frameCursor++;
                        long frameBefore = GC.GetAllocatedBytesForCurrentThread();
                        MoveAgitator(scene, simFrame);
                        Physics.Simulate(Dt);
                        long frameDelta = GC.GetAllocatedBytesForCurrentThread() - frameBefore;
                        if (frameDelta != 0)
                        {
                            allocatingFrames++;
                            if (sampleCount < MaxRecordedAllocSamples)
                                allocSamples[sampleCount++] = (simFrame, frameDelta);
                        }
                    }

                    elapsedTicks = Stopwatch.GetTimestamp() - t0;
                    allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
                    gc0 = GC.CollectionCount(0) - gc0Before;
                    gc1 = GC.CollectionCount(1) - gc1Before;
                    gc2 = GC.CollectionCount(2) - gc2Before;
                    lastAllocatingFrames = allocatingFrames;
                    lastAllocSampleCount = sampleCount;

                    if (allocDelta == 0 && gc0 + gc1 + gc2 == 0) break;
                    if (allocatingFrames > 6) break;
                }

                double bytesPerFrame = (double)allocDelta / MeasureFrames;
                double msPerFrame = elapsedTicks * 1000.0 / Stopwatch.Frequency / MeasureFrames;

                long colEnter = 0, colStay = 0, colExit = 0, trigEnter = 0, trigStay = 0, trigExit = 0;
                for (int i = 0; i < scene.Listeners.Count; i++)
                {
                    var l = scene.Listeners[i];
                    colEnter += l.CollisionEnterCount;
                    colStay += l.CollisionStayCount;
                    colExit += l.CollisionExitCount;
                    trigEnter += l.TriggerEnterCount;
                    trigStay += l.TriggerStayCount;
                    trigExit += l.TriggerExitCount;
                }

                string sampleSummary = "";
                if (lastAllocSampleCount > 0)
                {
                    var parts = new string[lastAllocSampleCount];
                    for (int i = 0; i < lastAllocSampleCount; i++)
                        parts[i] = $"({allocSamples[i].Frame},{allocSamples[i].Bytes})";
                    sampleSummary = $", samples=[{string.Join(", ", parts)}]";
                }

                string diag =
                    $"[bodies={bodyCount} ragdolls={ragdolls} contactEvent={subscribeContactEvent} win={windowUsed} allocFrames={lastAllocatingFrames}] " +
                    $"alloc={allocDelta} B ({bytesPerFrame:F2} B/f), time={msPerFrame:F3} ms/f, GC={gc0}/{gc1}/{gc2}, " +
                    $"Col(E/S/X)={colEnter}/{colStay}/{colExit}, Trig(E/S/X)={trigEnter}/{trigStay}/{trigExit}, ContactHeaders={contactEventHeaders}{sampleSummary}";
                m_Output.WriteLine(diag);

                Assert.True(colStay > 0, "Expected collision stay callbacks during storm");
                Assert.True(colEnter > 0 && colExit > 0, "Expected collision enter and exit churn during storm");
                Assert.True(trigStay > 0, "Expected trigger stay callbacks during storm");
                Assert.True(trigEnter > 0 && trigExit > 0, "Expected trigger enter and exit churn during storm");
                if (subscribeContactEvent) Assert.True(contactEventHeaders > 0, "Expected ContactEvent headers");
                Assert.True(allocDelta == 0, $"Expected 0 B steady-state allocation, got {allocDelta} B: {diag}");
                Assert.Equal(0, gc0);
                Assert.Equal(0, gc1);
                Assert.Equal(0, gc2);
            }
            finally
            {
                if (subscribeContactEvent) Physics.ContactEvent -= handler;
            }
        }

        [Fact]
        public void FixedUpdatePhysicsFixedUpdateLoop_AllocatesStrictlyZeroBytes()
        {
            PhysicsWorld.ClearDomainCaches();
            Physics.reuseCollisionCallbacks = true;
            Physics.simulationMode = SimulationMode.FixedUpdate;
            PhysicsWorld.EnsureRegistered();
            var scene = BuildStormScene(32, includeRagdolls: false);

            var runSystemMethod = typeof(PlayerLoopDriver).GetMethod(
                "RunSystem",
                BindingFlags.NonPublic | BindingFlags.Static);
            Assert.NotNull(runSystemMethod);
            var runSystem = (Action<UnityEngine.LowLevel.PlayerLoopSystem>)Delegate.CreateDelegate(
                typeof(Action<UnityEngine.LowLevel.PlayerLoopSystem>),
                runSystemMethod);
            var physicsFixedUpdateNode = new UnityEngine.LowLevel.PlayerLoopSystem
            {
                type = typeof(PL.FixedUpdate.PhysicsFixedUpdate),
            };
            Action runPhysicsFixedUpdate = () => runSystem(physicsFixedUpdateNode);

            const int WarmupFrames = 160;
            const int MeasureFrames = 200;

            for (int f = 0; f < WarmupFrames; f++)
            {
                MoveAgitator(scene, f);
                runPhysicsFixedUpdate();
            }

            for (int i = 0; i < scene.Listeners.Count; i++)
                scene.Listeners[i].ResetCounters();

            EmptyAllocationContext();
            int gc0Before = GC.CollectionCount(0);
            int gc1Before = GC.CollectionCount(1);
            int gc2Before = GC.CollectionCount(2);
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < MeasureFrames; f++)
            {
                MoveAgitator(scene, WarmupFrames + f);
                runPhysicsFixedUpdate();
            }

            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            int gc0 = GC.CollectionCount(0) - gc0Before;
            int gc1 = GC.CollectionCount(1) - gc1Before;
            int gc2 = GC.CollectionCount(2) - gc2Before;

            long totalCol = 0, totalTrig = 0;
            for (int i = 0; i < scene.Listeners.Count; i++)
            {
                totalCol += scene.Listeners[i].CollisionEnterCount + scene.Listeners[i].CollisionStayCount + scene.Listeners[i].CollisionExitCount;
                totalTrig += scene.Listeners[i].TriggerEnterCount + scene.Listeners[i].TriggerStayCount + scene.Listeners[i].TriggerExitCount;
            }

            Assert.True(totalCol > 0 && totalTrig > 0);
            Assert.Equal(0, allocDelta);
            Assert.Equal(0, gc0 + gc1 + gc2);
        }

        // ------------------------------------------------------------------ reuseCollisionCallbacks true vs false

        public sealed class SnapshotReceiver : MonoBehaviour
        {
            internal readonly List<Collision> Collisions = new List<Collision>();
            internal readonly List<(Collider Other, int Count, Vector3 FirstNormal, Vector3 RelVel)> Recorded =
                new List<(Collider, int, Vector3, Vector3)>();

            void OnCollisionEnter(Collision c) => Record(c);
            void OnCollisionStay(Collision c) => Record(c);

            void Record(Collision c)
            {
                Collisions.Add(c);
                var n = c.contactCount > 0 ? c.GetContact(0).normal : Vector3.zero;
                Recorded.Add((c.collider, c.contactCount, n, c.relativeVelocity));
            }
        }

        [Fact]
        public void ReuseCollisionCallbacks_TrueReusesInstanceAndFalsePreservesDistinctInstances()
        {
            var floor = Make("Floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);
            var floorRec = floor.AddComponent<SnapshotReceiver>();

            var box = Make("Box", new Vector3(0f, 0.50f, 0f));
            box.AddComponent<BoxCollider>();
            var rb = box.AddComponent<Rigidbody>();
            rb.sleepThreshold = 0f;
            var boxRec = box.AddComponent<SnapshotReceiver>();

            // Control 1: reuseCollisionCallbacks == true -> single pooled instance reused across callbacks.
            Physics.reuseCollisionCallbacks = true;
            for (int i = 0; i < 6; i++) Physics.Simulate(Dt);
            Assert.True(boxRec.Collisions.Count >= 3);
            Assert.True(floorRec.Collisions.Count >= 3);
            var shared = boxRec.Collisions[0];
            for (int i = 0; i < boxRec.Collisions.Count; i++)
            {
                Assert.Same(shared, boxRec.Collisions[i]);
                Assert.True(boxRec.Recorded[i].Count > 0);
            }
            for (int i = 0; i < floorRec.Collisions.Count; i++)
                Assert.Same(shared, floorRec.Collisions[i]);

            // Control 2: reuseCollisionCallbacks == false -> distinct instances stay intact after later steps.
            boxRec.Collisions.Clear();
            boxRec.Recorded.Clear();
            floorRec.Collisions.Clear();
            floorRec.Recorded.Clear();
            Physics.reuseCollisionCallbacks = false;

            for (int i = 0; i < 5; i++) Physics.Simulate(Dt);
            Assert.True(boxRec.Collisions.Count >= 3);
            for (int i = 0; i < boxRec.Collisions.Count; i++)
            {
                var c = boxRec.Collisions[i];
                Assert.NotSame(shared, c);
                for (int j = i + 1; j < boxRec.Collisions.Count; j++)
                    Assert.NotSame(c, boxRec.Collisions[j]);
                Assert.Same(boxRec.Recorded[i].Other, c.collider);
                Assert.Equal(boxRec.Recorded[i].Count, c.contactCount);
                Assert.Equal(boxRec.Recorded[i].FirstNormal, c.GetContact(0).normal);
            }
            for (int i = 0; i < floorRec.Collisions.Count; i++)
                for (int j = 0; j < boxRec.Collisions.Count; j++)
                    Assert.NotSame(floorRec.Collisions[i], boxRec.Collisions[j]);
        }

        // ------------------------------------------------------------------ mid-delivery toggling

        public sealed class FirstToggleScript : MonoBehaviour
        {
            internal bool? SetReuseTo;
            internal bool Retain;
            internal Collision Retained;
            internal Collider RecordedOther;
            internal int RecordedCount;
            internal Vector3 RecordedNormal;

            void OnCollisionEnter(Collision c) => Handle(c);
            void OnCollisionStay(Collision c) => Handle(c);

            void Handle(Collision c)
            {
                if (Retain && Retained == null)
                {
                    Retained = c;
                    RecordedOther = c.collider;
                    RecordedCount = c.contactCount;
                    RecordedNormal = c.contactCount > 0 ? c.GetContact(0).normal : Vector3.zero;
                }
                if (SetReuseTo.HasValue)
                {
                    Physics.reuseCollisionCallbacks = SetReuseTo.Value;
                    SetReuseTo = null;
                }
            }
        }

        public sealed class SecondRetainScript : MonoBehaviour
        {
            internal bool? SetReuseTo;
            internal Collision Retained;
            internal Collider RecordedOther;
            internal int RecordedCount;
            internal Vector3 RecordedNormal;

            void OnCollisionEnter(Collision c) => Handle(c);
            void OnCollisionStay(Collision c) => Handle(c);

            void Handle(Collision c)
            {
                if (Retained == null)
                {
                    Retained = c;
                    RecordedOther = c.collider;
                    RecordedCount = c.contactCount;
                    RecordedNormal = c.contactCount > 0 ? c.GetContact(0).normal : Vector3.zero;
                }
                if (SetReuseTo.HasValue)
                {
                    Physics.reuseCollisionCallbacks = SetReuseTo.Value;
                    SetReuseTo = null;
                }
            }
        }

        [Theory]
        [InlineData(true, false)]
        [InlineData(true, true)]
        [InlineData(false, false)]
        [InlineData(false, true)]
        public void MidDeliveryToggle_SameGameObjectTwoScripts_NeverCorruptsRetainedCollisions(
            bool startReused, bool subscribeContactEvent)
        {
            var floor = Make("Floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);
            // Floor also listens so subsequent same-step callbacks overwrite s_ReusedCollision if not detached.
            floor.AddComponent<StormListener>();

            var box = Make("Box", new Vector3(0f, 0.50f, 0f));
            box.AddComponent<BoxCollider>();
            var rb = box.AddComponent<Rigidbody>();
            rb.sleepThreshold = 0f;

            var first = box.AddComponent<FirstToggleScript>();
            var second = box.AddComponent<SecondRetainScript>();
            first.Retain = true;
            first.SetReuseTo = !startReused;
            // Re-enable reuse on second script if we toggled true -> false so later steps actively reuse s_ReusedCollision.
            second.SetReuseTo = true;

            Physics.ContactEventDelegate handler = (_, __) => { };
            if (subscribeContactEvent) Physics.ContactEvent += handler;
            try
            {
                Physics.reuseCollisionCallbacks = startReused;
                for (int i = 0; i < 6; i++) Physics.Simulate(Dt);

                Assert.NotNull(first.Retained);
                Assert.NotNull(second.Retained);

                if (startReused)
                {
                    // Script1 ran under true and switched to false -> singleton detached, Script2 got a fresh distinct copy,
                    // then Script2 switched back to true -> subsequent floor/step callbacks must NOT overwrite either retained copy!
                    Assert.NotSame(first.Retained, second.Retained);
                    Assert.Same(first.RecordedOther, first.Retained.collider);
                    Assert.Equal(first.RecordedCount, first.Retained.contactCount);
                    Assert.Equal(first.RecordedNormal, first.Retained.GetContact(0).normal);

                    Assert.Same(second.RecordedOther, second.Retained.collider);
                    Assert.Equal(second.RecordedCount, second.Retained.contactCount);
                    Assert.Equal(second.RecordedNormal, second.Retained.GetContact(0).normal);
                }
                else
                {
                    // Script1 ran under false and retained a distinct instance, then switched to true ->
                    // Script2 ran under true (receiving the shared singleton), leaving Script1's retained copy untouched!
                    Assert.NotSame(first.Retained, second.Retained);
                    Assert.Same(first.RecordedOther, first.Retained.collider);
                    Assert.Equal(first.RecordedCount, first.Retained.contactCount);
                    Assert.Equal(first.RecordedNormal, first.Retained.GetContact(0).normal);
                }
            }
            finally
            {
                if (subscribeContactEvent) Physics.ContactEvent -= handler;
            }
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void MidDeliveryToggle_InsideContactEventHandler_AppliesToBufferedCallbacks(bool startReused)
        {
            var floor = Make("Floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);
            var floorRec = floor.AddComponent<SnapshotReceiver>();

            var box = Make("Box", new Vector3(0f, 0.50f, 0f));
            box.AddComponent<BoxCollider>();
            var rb = box.AddComponent<Rigidbody>();
            rb.sleepThreshold = 0f;
            var boxRec = box.AddComponent<SnapshotReceiver>();

            bool toggled = false;
            Physics.ContactEventDelegate handler = (_, headers) =>
            {
                if (!toggled && headers.Length > 0)
                {
                    toggled = true;
                    Physics.reuseCollisionCallbacks = !startReused;
                }
            };
            Physics.ContactEvent += handler;
            try
            {
                Physics.reuseCollisionCallbacks = startReused;
                for (int i = 0; i < 6; i++) Physics.Simulate(Dt);

                Assert.True(toggled);
                Assert.True(boxRec.Collisions.Count >= 2);
                Assert.True(floorRec.Collisions.Count >= 2);

                if (startReused)
                {
                    // ContactEvent switched reuse true -> false before buffered callbacks ran:
                    // all delivered callbacks must be distinct intact Collision objects.
                    for (int i = 0; i < boxRec.Collisions.Count; i++)
                    {
                        for (int j = i + 1; j < boxRec.Collisions.Count; j++)
                            Assert.NotSame(boxRec.Collisions[i], boxRec.Collisions[j]);
                        Assert.Same(boxRec.Recorded[i].Other, boxRec.Collisions[i].collider);
                        Assert.Equal(boxRec.Recorded[i].Count, boxRec.Collisions[i].contactCount);
                        Assert.Equal(boxRec.Recorded[i].FirstNormal, boxRec.Collisions[i].GetContact(0).normal);
                    }
                    Assert.NotSame(boxRec.Collisions[0], floorRec.Collisions[0]);
                }
                else
                {
                    // ContactEvent switched reuse false -> true before buffered callbacks ran:
                    // all delivered callbacks reuse the shared singleton.
                    var shared = boxRec.Collisions[0];
                    for (int i = 0; i < boxRec.Collisions.Count; i++)
                        Assert.Same(shared, boxRec.Collisions[i]);
                    for (int i = 0; i < floorRec.Collisions.Count; i++)
                        Assert.Same(shared, floorRec.Collisions[i]);
                }
            }
            finally
            {
                Physics.ContactEvent -= handler;
            }
        }

        // ------------------------------------------------------------------ GetContact / GetContacts vs .contacts

        public sealed class ContactAccessorTester : MonoBehaviour
        {
            internal bool Verified;
            internal bool VerifyCopyOnContacts;
            internal long ZeroAllocBytes = -1;
            internal long ContactsPropAllocBytes = -1;
            readonly ContactPoint[] m_Buf = new ContactPoint[8];
            readonly ContactPoint[] m_SmallBuf = new ContactPoint[1];
            readonly List<ContactPoint> m_List = new List<ContactPoint>(8);

            void OnCollisionStay(Collision c)
            {
                int count = c.contactCount;
                if (count < 2 || Verified) return;

                // Edge cases: out-of-range index and null buffers.
                Assert.Throws<ArgumentOutOfRangeException>(() => c.GetContact(-1));
                Assert.Throws<ArgumentOutOfRangeException>(() => c.GetContact(count));
                Assert.Throws<NullReferenceException>(() => c.GetContacts((ContactPoint[])null));
                Assert.Throws<NullReferenceException>(() => c.GetContacts((List<ContactPoint>)null));

                // Truncation into smaller array.
                Assert.Equal(1, c.GetContacts(m_SmallBuf));
                Assert.Equal(c.GetContact(0).point, m_SmallBuf[0].point);

                // Warm up & verify exact equality across GetContact, GetContacts(array), GetContacts(list), .contacts.
                int nArr = c.GetContacts(m_Buf);
                int nList = c.GetContacts(m_List);
                Assert.Equal(count, nArr);
                Assert.Equal(count, nList);
                for (int i = 0; i < count; i++)
                {
                    var cp = c.GetContact(i);
                    Assert.Equal(cp.point, m_Buf[i].point);
                    Assert.Equal(cp.normal, m_Buf[i].normal);
                    Assert.Equal(cp.point, m_List[i].point);
                    Assert.Equal(cp.normal, m_List[i].normal);
                }

                // Measure GetContact + GetContacts(array) + GetContacts(list) -> strict 0 B.
                EmptyAllocationContext();
                long b0 = GC.GetAllocatedBytesForCurrentThread();
                float sum = 0f;
                for (int iter = 0; iter < 64; iter++)
                {
                    for (int i = 0; i < count; i++) sum += c.GetContact(i).separation;
                    sum += c.GetContacts(m_Buf);
                    sum += c.GetContacts(m_List);
                }
                ZeroAllocBytes = GC.GetAllocatedBytesForCurrentThread() - b0;
                GC.KeepAlive(sum);

                if (VerifyCopyOnContacts)
                {
                    // .contacts returns a fresh array copy on every call (matching Unity docs)
                    // and mutating it does not mutate the Collision's backing buffer.
                    EmptyAllocationContext();
                    long b1 = GC.GetAllocatedBytesForCurrentThread();
                    var copy1 = c.contacts;
                    var copy2 = c.contacts;
                    ContactsPropAllocBytes = GC.GetAllocatedBytesForCurrentThread() - b1;

                    Assert.NotSame(copy1, copy2);
                    Assert.Equal(count, copy1.Length);
                    Assert.Equal(c.GetContact(0).point, copy1[0].point);
                    copy1[0] = default;
                    Assert.Equal(copy2[0].point, c.GetContact(0).point);
                }

                Verified = true;
            }
        }

        [Fact]
        public void ContactAccessors_GetContactAndGetContactsAllocateZeroWhileContactsPropertyCopies()
        {
            Physics.reuseCollisionCallbacks = true;
            var floor = Make("Floor", new Vector3(0f, -0.5f, 0f));
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);

            var box = Make("Box", new Vector3(0f, 0.50f, 0f));
            box.AddComponent<BoxCollider>();
            var rb = box.AddComponent<Rigidbody>();
            rb.sleepThreshold = 0f;
            var tester = box.AddComponent<ContactAccessorTester>();
            tester.VerifyCopyOnContacts = true;

            for (int i = 0; i < 10 && !tester.Verified; i++) Physics.Simulate(Dt);

            Assert.True(tester.Verified);
            Assert.Equal(0, tester.ZeroAllocBytes);
            Assert.True(tester.ContactsPropAllocBytes > 0, "Expected Collision.contacts to allocate fresh ContactPoint[] copies");
        }

        // ------------------------------------------------------------------ trigger storm zero-alloc

        [Fact]
        public void TriggerCallbacks_RepeatedEnterStayExitAllocatesStrictlyZero()
        {
            PhysicsWorld.ClearDomainCaches();
            Physics.reuseCollisionCallbacks = true;

            var zone = Make("TriggerZone", Vector3.zero);
            var zoneCol = zone.AddComponent<BoxCollider>();
            zoneCol.size = new Vector3(2f, 2f, 2f);
            zoneCol.isTrigger = true;
            var zoneListener = zone.AddComponent<StormListener>();

            var mover = Make("Mover", new Vector3(-3f, 0f, 0f));
            mover.AddComponent<SphereCollider>().radius = 0.5f;
            var rb = mover.AddComponent<Rigidbody>();
            rb.isKinematic = true;
            var moverListener = mover.AddComponent<StormListener>();

            void StepOscillator(int step)
            {
                float x = Mathf.Sin(step * 0.25f) * 3f;
                rb.MovePosition(new Vector3(x, 0f, 0f));
                Physics.Simulate(Dt);
            }

            // Warm up 2 full oscillation cycles.
            for (int i = 0; i < 60; i++) StepOscillator(i);

            zoneListener.ResetCounters();
            moverListener.ResetCounters();

            EmptyAllocationContext();
            int gc0Before = GC.CollectionCount(0);
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int i = 0; i < 200; i++) StepOscillator(60 + i);

            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            int gc0 = GC.CollectionCount(0) - gc0Before;

            Assert.True(zoneListener.TriggerEnterCount >= 6);
            Assert.True(zoneListener.TriggerStayCount >= 40);
            Assert.True(zoneListener.TriggerExitCount >= 6);
            Assert.Equal(zoneListener.TriggerEnterCount, moverListener.TriggerEnterCount);
            Assert.Equal(zoneListener.TriggerExitCount, moverListener.TriggerExitCount);
            Assert.Equal(0, allocDelta);
            Assert.Equal(0, gc0);
        }

        // ------------------------------------------------------------------ domain reload cleanup

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void RunShortLivedCollisionAndDestroy()
        {
            var floor = new GameObject("ReloadFloor");
            floor.transform.position = new Vector3(0f, -0.5f, 0f);
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);
            floor.AddComponent<StormListener>();

            var box = new GameObject("ReloadBox");
            box.transform.position = new Vector3(0f, 0.55f, 0f);
            box.AddComponent<BoxCollider>();
            var rb = box.AddComponent<Rigidbody>();
            rb.sleepThreshold = 0f;
            box.AddComponent<StormListener>();
            box.AddComponent<SecondaryStormListener>();

            Physics.ContactEventDelegate handler = (_, __) => { };
            Physics.ContactEvent += handler;
            try
            {
                Physics.reuseCollisionCallbacks = true;
                for (int i = 0; i < 5; i++) Physics.Simulate(Dt);
            }
            finally
            {
                Physics.ContactEvent -= handler;
            }

            Object.DestroyImmediate(box);
            Object.DestroyImmediate(floor);
            Physics.Simulate(Dt);
        }

        [Fact]
        public void DomainReload_ClearDomainCachesReleasesPooledCollisionAndPairReferences()
        {
            RunShortLivedCollisionAndDestroy();

            var topoField = typeof(PhysicsWorld).GetField("s_ContactTopologyVersion", BindingFlags.NonPublic | BindingFlags.Static);
            Assert.NotNull(topoField);
            long topoBefore = (long)topoField.GetValue(null);

            // Clear all 3D physics domain caches & pools (as triggered by GameDomain / EditStartupDomainReload).
            PhysicsWorld.ClearDomainCaches();

            Assert.True((long)topoField.GetValue(null) > topoBefore);

            var reusedField = typeof(PhysicsWorld).GetField("s_ReusedCollision", BindingFlags.NonPublic | BindingFlags.Static);
            Assert.NotNull(reusedField);
            var reused = (Collision)reusedField.GetValue(null);
            Assert.Null(reused.m_Collider);
            Assert.Null(reused.m_Body);
            Assert.Null(reused.m_Self);
            Assert.Equal(0, reused.contactCount);
            Assert.Empty(reused.m_Contacts);

            var defaultSpace = PhysicsWorld.DefaultSpace;
            Assert.Empty(defaultSpace.PairSlots);
            Assert.Equal(0, defaultSpace.PairSlotCount);
            Assert.Empty(defaultSpace.FreePairSlots);
            Assert.Empty(defaultSpace.RetiredPairSlots);
            var callbackTablesField = typeof(PhysicsWorld).GetField("s_CallbackTables", BindingFlags.NonPublic | BindingFlags.Static);
            var deliverPoolField = typeof(PhysicsWorld).GetField("s_DeliverBatchPool", BindingFlags.NonPublic | BindingFlags.Static);
            var headersField = typeof(PhysicsWorld).GetField("s_ContactEventHeaders", BindingFlags.NonPublic | BindingFlags.Static);
            var pairsField = typeof(PhysicsWorld).GetField("s_ContactEventPairs", BindingFlags.NonPublic | BindingFlags.Static);
            Assert.Empty((System.Collections.ICollection)callbackTablesField.GetValue(null));
            Assert.Empty((System.Collections.ICollection)deliverPoolField.GetValue(null));
            Assert.Empty((Array)headersField.GetValue(null));
            Assert.Empty((Array)pairsField.GetValue(null));

            // Confirm simulation resumes cleanly at 0 B/f after domain cache clear.
            var scene = BuildStormScene(32, includeRagdolls: false);
            Physics.reuseCollisionCallbacks = true;
            for (int f = 0; f < 160; f++)
            {
                MoveAgitator(scene, f);
                Physics.Simulate(Dt);
            }
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int f = 0; f < 100; f++)
            {
                MoveAgitator(scene, 160 + f);
                Physics.Simulate(Dt);
            }
            Assert.Equal(0, GC.GetAllocatedBytesForCurrentThread() - before);
        }

        // ------------------------------------------------------------------ local physics scene unload during callbacks

        sealed class UnloadSceneCallbackReceiver : MonoBehaviour
        {
            public int SceneHandle;
            public string TargetPhase;
            public int Fired;

            void MaybeUnload(string phase)
            {
                if (phase != TargetPhase || Fired > 0) return;
                Fired++;
                PhysicsWorld.ReleaseLocal(SceneHandle);
            }

            void OnCollisionEnter(Collision c) => MaybeUnload("CollisionEnter");
            void OnCollisionExit(Collision c) => MaybeUnload("CollisionExit");
            void OnTriggerEnter(Collider other) => MaybeUnload("TriggerEnter");
        }

        [Theory]
        [InlineData("CollisionEnter", false)]
        [InlineData("CollisionEnter", true)]
        [InlineData("CollisionExit", false)]
        [InlineData("CollisionExit", true)]
        [InlineData("TriggerEnter", false)]
        [InlineData("TriggerEnter", true)]
        public void ReleaseLocalDuringStepCallbacks_NeverThrowsOrLeaksPairSlots(string phase, bool subscribeContactEvent)
        {
            var prevActive = SceneManager.GetActiveScene();
            var localScene = SceneManager.CreateScene(
                $"ZeroAllocLocal_{phase}_{subscribeContactEvent}_{Guid.NewGuid():N}",
                new CreateSceneParameters(LocalPhysicsMode.Physics3D));
            SceneManager.SetActiveScene(localScene);
            var physics = localScene.GetPhysicsScene();
            var space = PhysicsWorld.LocalOf(localScene.handle);
            Assert.NotNull(space);

            bool contactEventRan = false;
            Physics.ContactEventDelegate handler = (_, __) => contactEventRan = true;
            if (subscribeContactEvent) Physics.ContactEvent += handler;

            try
            {
                // Add two pairs in the local scene so unloading during the first pair's callback
                // still exercises subsequent snapshot entries and deferred PairSlots cleanup.
                var floor = new GameObject("LocalFloor");
                floor.transform.position = new Vector3(0f, -0.5f, 0f);
                var floorCol = floor.AddComponent<BoxCollider>();
                floorCol.size = new Vector3(20f, 1f, 20f);
                floorCol.providesContacts = subscribeContactEvent;

                var boxA = new GameObject("LocalBoxA");
                boxA.transform.position = new Vector3(0f, 0.5f, 0f);
                var colA = boxA.AddComponent<BoxCollider>();
                colA.isTrigger = phase == "TriggerEnter";
                colA.providesContacts = subscribeContactEvent;
                var rbA = boxA.AddComponent<Rigidbody>();
                rbA.sleepThreshold = 0f;
                var recA = boxA.AddComponent<UnloadSceneCallbackReceiver>();
                recA.SceneHandle = localScene.handle;
                recA.TargetPhase = phase;

                var boxB = new GameObject("LocalBoxB");
                boxB.transform.position = new Vector3(3f, 0.5f, 0f);
                var colB = boxB.AddComponent<BoxCollider>();
                colB.providesContacts = subscribeContactEvent;
                var rbB = boxB.AddComponent<Rigidbody>();
                rbB.sleepThreshold = 0f;
                boxB.AddComponent<StormListener>();

                SceneManager.SetActiveScene(prevActive);
                Physics.reuseCollisionCallbacks = true;

                if (phase == "CollisionExit")
                {
                    // Establish contact first, then lift boxA to trigger OnCollisionExit.
                    for (int i = 0; i < 4; i++) physics.Simulate(Dt);
                    boxA.transform.position = new Vector3(0f, 10f, 0f);
                    rbA.position = new Vector3(0f, 10f, 0f);
                    rbA.linearVelocity = Vector3.zero;
                    physics.Simulate(Dt);
                }
                else
                {
                    for (int i = 0; i < 4 && recA.Fired == 0; i++) physics.Simulate(Dt);
                }

                Assert.Equal(1, recA.Fired);
                Assert.True(space.Released);
                Assert.Equal(0, space.ActivePairSnapshots);
                Assert.Empty(space.PairSlots);
                Assert.Equal(0, space.PairSlotCount);
                Assert.Empty(space.RetiredPairSlots);
                if (subscribeContactEvent && phase != "TriggerEnter")
                    Assert.True(contactEventRan);
            }
            finally
            {
                if (subscribeContactEvent) Physics.ContactEvent -= handler;
                SceneManager.SetActiveScene(prevActive);
                SceneOperations.UnloadIfLoaded(localScene);
            }
        }

        // ------------------------------------------------------------------ callback edge cases

        abstract class BasePrivateCollisionReceiver : MonoBehaviour
        {
            public int BaseCollisionCalls;
            public int BaseTriggerCalls;
            void OnCollisionEnter(Collision c) => BaseCollisionCalls++;
            void OnTriggerEnter(Collider other) => BaseTriggerCalls++;
        }

        sealed class DerivedPrivateCollisionReceiver : BasePrivateCollisionReceiver { }

        sealed class ZeroArgCallbackReceiver : MonoBehaviour
        {
            public int CollisionCalls;
            public int TriggerCalls;
            void OnCollisionEnter() => CollisionCalls++;
            void OnTriggerEnter() => TriggerCalls++;
        }

        sealed class DisabledVoidCallbackReceiver : MonoBehaviour
        {
            public int CollisionCalls;
            public int TriggerCalls;
            void OnCollisionEnter(Collision c) => CollisionCalls++;
            void OnTriggerEnter(Collider other) => TriggerCalls++;
        }

        sealed class DisabledCoroutineCallbackReceiver : MonoBehaviour
        {
            public int CoroutineSteps;

            IEnumerator OnCollisionEnter(Collision c)
            {
                CoroutineSteps++;
                yield return null;
                CoroutineSteps++;
            }
        }

        sealed class ReuseTogglingCoroutineReceiver : MonoBehaviour
        {
            public Collision Captured;
            public int ContactCountAtCapture;
            public Collider ColliderAtCapture;
            public bool CoroutineEntered;

            IEnumerator OnCollisionEnter(Collision c)
            {
                CoroutineEntered = true;
                Captured = c;
                ContactCountAtCapture = c.contactCount;
                ColliderAtCapture = c.collider;
                Physics.reuseCollisionCallbacks = false;
                yield return null;
            }
        }

        [Fact]
        public void CallbackDispatch_DisabledZeroArgInheritedPrivateAndCoroutineToggle()
        {
            var floor = new GameObject("EdgeFloor"); m_Made.Add(floor);
            floor.transform.position = new Vector3(0f, -0.5f, 0f);
            floor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);

            var box = new GameObject("EdgeBox"); m_Made.Add(box);
            box.transform.position = new Vector3(0f, 0.5f, 0f);
            box.AddComponent<BoxCollider>();
            box.AddComponent<Rigidbody>().sleepThreshold = 0f;

            var disabledVoid = box.AddComponent<DisabledVoidCallbackReceiver>();
            disabledVoid.enabled = false;
            var disabledCoroutine = box.AddComponent<DisabledCoroutineCallbackReceiver>();
            disabledCoroutine.enabled = false;
            var zeroArgRec = box.AddComponent<ZeroArgCallbackReceiver>();
            var derivedRec = box.AddComponent<DerivedPrivateCollisionReceiver>();
            var coroutineRec = box.AddComponent<ReuseTogglingCoroutineReceiver>();

            var zone = new GameObject("EdgeTrigger"); m_Made.Add(zone);
            zone.transform.position = new Vector3(0f, 0.5f, 0f);
            zone.AddComponent<BoxCollider>().isTrigger = true;

            Physics.reuseCollisionCallbacks = true;
            for (int i = 0; i < 4; i++) Physics.Simulate(Dt);

            // Unity delivers collision/trigger callbacks to disabled MonoBehaviours on active GameObjects,
            // but does not start returned IEnumerator coroutines on disabled behaviours.
            Assert.True(disabledVoid.CollisionCalls >= 1);
            Assert.True(disabledVoid.TriggerCalls >= 1);
            Assert.Equal(0, disabledCoroutine.CoroutineSteps);

            Assert.True(zeroArgRec.CollisionCalls >= 1);
            Assert.True(zeroArgRec.TriggerCalls >= 1);
            Assert.True(derivedRec.BaseCollisionCalls >= 1);
            Assert.True(derivedRec.BaseTriggerCalls >= 1);
            Assert.True(coroutineRec.CoroutineEntered);
            Assert.NotNull(coroutineRec.Captured);

            // Subsequent steps with reuse re-enabled must not overwrite the collision captured by the coroutine
            // right before it toggled reuseCollisionCallbacks = false.
            Physics.reuseCollisionCallbacks = true;
            var secondFloor = new GameObject("EdgeSecondFloor"); m_Made.Add(secondFloor);
            secondFloor.transform.position = new Vector3(0f, 2.0f, 0f);
            secondFloor.AddComponent<BoxCollider>().size = new Vector3(10f, 1f, 10f);
            var secondBox = new GameObject("EdgeSecondBox"); m_Made.Add(secondBox);
            secondBox.transform.position = new Vector3(0f, 3.0f, 0f);
            secondBox.AddComponent<BoxCollider>();
            secondBox.AddComponent<Rigidbody>().sleepThreshold = 0f;
            secondBox.AddComponent<StormListener>();

            for (int i = 0; i < 4; i++) Physics.Simulate(Dt);

            Assert.Equal(coroutineRec.ContactCountAtCapture, coroutineRec.Captured.contactCount);
            Assert.Same(coroutineRec.ColliderAtCapture, coroutineRec.Captured.collider);
        }

        sealed class MutatingFirstReceiver : MonoBehaviour
        {
            public GameObject DeactivateTarget;
            public Collider DisableLaterCollider;
            public int Calls;

            void OnCollisionEnter(Collision c)
            {
                Calls++;
                if (DeactivateTarget != null) DeactivateTarget.SetActive(false);
                if (DisableLaterCollider != null) DisableLaterCollider.enabled = false;
            }
        }

        sealed class CountingCollisionReceiver : MonoBehaviour
        {
            public int Calls;
            void OnCollisionEnter(Collision c) => Calls++;
        }

        [Fact]
        public void CallbackMutations_DeactivateParentAndDisableLaterPairCollider()
        {
            var prevActive = SceneManager.GetActiveScene();
            Scene localScene;
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                localScene = SceneManager.CreateScene(
                    $"ZeroAllocMut_{Guid.NewGuid():N}",
                    new CreateSceneParameters(LocalPhysicsMode.Physics3D));
                SceneManager.SetActiveScene(localScene);
                var floor = new GameObject("MutFloor");
                floor.transform.position = new Vector3(0f, -0.5f, 0f);
                floor.AddComponent<BoxCollider>().size = new Vector3(20f, 1f, 20f);
            }
            var physics = localScene.GetPhysicsScene();
            var space = PhysicsWorld.LocalOf(localScene.handle);
            try
            {
                // Pair 1: compound root + child collider where child's script deactivates the
                // parent Rigidbody GO and disables Pair 2's collider synchronously during OnCollisionEnter
                // (calling ForgetPairs while ActivePairSnapshots > 0).
                var parentRoot = new GameObject("MutParent");
                parentRoot.transform.position = new Vector3(0f, 0.5f, 0f);
                parentRoot.AddComponent<Rigidbody>().sleepThreshold = 0f;
                var parentCounter = parentRoot.AddComponent<CountingCollisionReceiver>();

                var child = new GameObject("MutChild");
                child.transform.SetParent(parentRoot.transform, false);
                child.AddComponent<BoxCollider>();

                var first = child.AddComponent<MutatingFirstReceiver>();

                // Pair 2: separate box touching the floor in the same step.
                var laterBox = new GameObject("MutLaterBox");
                laterBox.transform.position = new Vector3(4f, 0.5f, 0f);
                var laterCol = laterBox.AddComponent<BoxCollider>();
                laterBox.AddComponent<Rigidbody>().sleepThreshold = 0f;
                laterBox.AddComponent<CountingCollisionReceiver>();

                first.DeactivateTarget = parentRoot;
                first.DisableLaterCollider = laterCol;

                SceneManager.SetActiveScene(prevActive);
                Physics.reuseCollisionCallbacks = true;
                for (int i = 0; i < 4 && first.Calls == 0; i++) physics.Simulate(Dt);

                Assert.Equal(1, first.Calls);
                Assert.Equal(0, parentCounter.Calls);
                Assert.Equal(0, space.ActivePairSnapshots);
                Assert.Empty(space.RetiredPairSlots);
                Assert.False(laterCol.enabled);
            }
            finally
            {
                SceneManager.SetActiveScene(prevActive);
                SceneOperations.UnloadIfLoaded(localScene);
            }
        }

        // ------------------------------------------------------------------ child collider far-from-origin & ApplyMass zero-alloc

        [Fact]
        public void ChildCollider_FarFromOriginMovingDynamicBody_NeverSpuriouslyRebuildsOrAllocates()
        {
            PhysicsWorld.ClearDomainCaches();
            Physics.reuseCollisionCallbacks = true;

            // Root dynamic body with direct child and grandchild colliders far from world origin.
            var rootBody = Make("FarRootBody", new Vector3(250f, -400f, -180f));
            rootBody.transform.localScale = new Vector3(1.25f, 1.0f, 0.8f);
            var rootRb = rootBody.AddComponent<Rigidbody>();
            rootRb.sleepThreshold = 0f;
            rootRb.angularVelocity = new Vector3(1.7f, -2.3f, 1.1f);

            var child = Make("FarChildCollider", Vector3.zero);
            child.transform.SetParent(rootBody.transform, false);
            child.transform.localPosition = new Vector3(0.25f, -0.1f, 0.15f);
            child.transform.localRotation = Quaternion.Euler(15f, -25f, 10f);
            var childCol = child.AddComponent<BoxCollider>();
            childCol.size = new Vector3(0.55f, 0.55f, 0.55f);

            var grandChild = Make("FarGrandChildCollider", Vector3.zero);
            grandChild.transform.SetParent(child.transform, false);
            grandChild.transform.localPosition = new Vector3(0f, 0.4f, -0.2f);
            var grandCol = grandChild.AddComponent<SphereCollider>();
            grandCol.radius = 0.25f;

            // Parented dynamic body under a far, rotated, scaled container.
            var container = Make("FarContainer", new Vector3(-500f, 300f, 420f));
            container.transform.rotation = Quaternion.Euler(20f, 45f, -15f);
            var parentedBody = Make("FarParentedBody", Vector3.zero);
            parentedBody.transform.SetParent(container.transform, false);
            var parentedRb = parentedBody.AddComponent<Rigidbody>();
            parentedRb.sleepThreshold = 0f;
            parentedRb.angularVelocity = new Vector3(-1.3f, 1.9f, -0.8f);

            var parentedChild = Make("FarParentedChild", Vector3.zero);
            parentedChild.transform.SetParent(parentedBody.transform, false);
            parentedChild.transform.localPosition = new Vector3(-0.3f, 0.2f, 0.1f);
            var parentedChildCol = parentedChild.AddComponent<BoxCollider>();
            parentedChildCol.size = new Vector3(0.5f, 0.5f, 0.5f);

            // Warm up initial flush & sync.
            for (int i = 0; i < 10; i++) Physics.Simulate(Dt);

            ulong childShapeBefore = childCol.m_Shape;
            ulong grandShapeBefore = grandCol.m_Shape;
            ulong parentedChildShapeBefore = parentedChildCol.m_Shape;
            Assert.NotEqual(0UL, childShapeBefore);
            Assert.NotEqual(0UL, grandShapeBefore);
            Assert.NotEqual(0UL, parentedChildShapeBefore);

            long pushesBefore = PhysicsWorld.s_SyncNativeTransformPushes;
            long rebuildsBefore = PhysicsWorld.s_ShapeRebuilds;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < 200; f++)
                Physics.Simulate(Dt);

            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            long pushesDelta = PhysicsWorld.s_SyncNativeTransformPushes - pushesBefore;
            long rebuildsDelta = PhysicsWorld.s_ShapeRebuilds - rebuildsBefore;

            Assert.Equal(0, allocDelta);
            Assert.Equal(0, pushesDelta);
            Assert.Equal(0, rebuildsDelta);
            Assert.Equal(childShapeBefore, childCol.m_Shape);
            Assert.Equal(grandShapeBefore, grandCol.m_Shape);
            Assert.Equal(parentedChildShapeBefore, parentedChildCol.m_Shape);

            // Verify body actually fell far from its starting coordinates during the measured window.
            Assert.True(rootBody.transform.position.y < -450f, $"Expected far body to keep falling, got y={rootBody.transform.position.y}");

            // Control: explicitly moving child.localPosition MUST still sync and move the PhysX shape.
            rootRb.isKinematic = true;
            rootRb.position = new Vector3(1000f, -1000f, 1000f);
            rootRb.rotation = Quaternion.identity;
            rootBody.transform.position = new Vector3(1000f, -1000f, 1000f);
            rootBody.transform.rotation = Quaternion.identity;
            rootBody.transform.localScale = Vector3.one;
            child.transform.localPosition = Vector3.zero;
            child.transform.localRotation = Quaternion.identity;
            Physics.SyncTransforms();

            Assert.True(Physics.CheckSphere(new Vector3(1000f, -1000f, 1000f), 0.15f));
            Assert.False(Physics.CheckSphere(new Vector3(1005f, -1000f, 1000f), 0.15f));

            child.transform.localPosition = new Vector3(5f, 0f, 0f);
            Physics.SyncTransforms();

            Assert.False(Physics.CheckSphere(new Vector3(1000f, -1000f, 1000f), 0.15f));
            Assert.True(Physics.CheckSphere(new Vector3(1005f, -1000f, 1000f), 0.15f));
        }

        [Fact]
        public void ParentedStaticCollider_FarFromOriginMovingParent_NeverSpuriouslyRebuildsOrAllocates()
        {
            PhysicsWorld.ClearDomainCaches();

            // Parented static collider far from world origin where Transform.position and
            // localToWorldMatrix.m03..m23 can differ by 1 ULP in float32.
            var parent = Make("FarStaticParent", new Vector3(1000f, 1000f, 1000f));
            parent.transform.rotation = Quaternion.Euler(20f, 45f, -15f);

            var child = Make("FarStaticChild", Vector3.zero);
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(300.1f, -200.3f, 150.7f);
            var childCol = child.AddComponent<BoxCollider>();
            childCol.size = Vector3.one;

            Physics.Simulate(Dt);

            Assert.NotEqual(0UL, childCol.m_Shape);
            Assert.Equal(0f, childCol.m_ShapeMatrix.m03);
            Assert.Equal(0f, childCol.m_ShapeMatrix.m13);
            Assert.Equal(0f, childCol.m_ShapeMatrix.m23);
            Assert.True(PhysicsWorld.SameShapeMatrix(PhysicsWorld.ToBodyMatrix(child.transform, child.transform), childCol.m_ShapeMatrix));

            long rebuildsBefore = PhysicsWorld.s_ShapeRebuilds;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < 32; f++)
            {
                parent.transform.position = new Vector3(1000f + f * 3.5f, 1000f - f * 1.25f, 1000f + f * 2.75f);
                Physics.Simulate(Dt);
            }

            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            long rebuildsDelta = PhysicsWorld.s_ShapeRebuilds - rebuildsBefore;

            Assert.Equal(0, allocDelta);
            Assert.Equal(0, rebuildsDelta);

            Vector3 movedCenter = child.transform.position;
            Assert.True(Physics.CheckSphere(movedCenter, 0.25f));
            Assert.False(Physics.CheckSphere(movedCenter + new Vector3(4f, 0f, 0f), 0.25f));

            // Control: changing child scale MUST trigger a shape rebuild.
            child.transform.localScale = new Vector3(2f, 1f, 1f);
            Physics.SyncTransforms();
            Assert.True(PhysicsWorld.s_ShapeRebuilds > rebuildsBefore, "Expected scale change to rebuild static collider shape");
        }

        [Fact]
        public void ApplyMass_ImplicitCompoundInertiaTensor_AllocatesStrictlyZeroBytesAndDiagonalizesAccurately()
        {
            var root = Make("AsymmetricBody", Vector3.zero);
            var rb = root.AddComponent<Rigidbody>();
            rb.mass = 4f;
            rb.useGravity = false;

            // Two off-axis child colliders produce a non-diagonal 3x3 inertia tensor so Jacobi sweeps execute.
            var c1 = Make("OffsetBoxA", Vector3.zero);
            c1.transform.SetParent(root.transform, false);
            c1.transform.localPosition = new Vector3(0.6f, 0.3f, -0.2f);
            c1.transform.localRotation = Quaternion.Euler(25f, 40f, -15f);
            c1.AddComponent<BoxCollider>().size = new Vector3(1.2f, 0.4f, 0.6f);

            var c2 = Make("OffsetBoxB", Vector3.zero);
            c2.transform.SetParent(root.transform, false);
            c2.transform.localPosition = new Vector3(-0.4f, -0.5f, 0.7f);
            c2.AddComponent<BoxCollider>().size = new Vector3(0.5f, 0.9f, 0.4f);

            Physics.Simulate(Dt);
            rb.ApplyMass();

            Vector3 moments = rb.inertiaTensor;
            Quaternion axes = rb.inertiaTensorRotation;
            Assert.True(moments.x > 0f && moments.y > 0f && moments.z > 0f);
            Assert.InRange(Mathf.Sqrt(axes.x * axes.x + axes.y * axes.y + axes.z * axes.z + axes.w * axes.w), 0.999f, 1.001f);
            // Non-diagonal compound shape should produce non-trivial principal axes rotation.
            Assert.True(Quaternion.Angle(Quaternion.identity, axes) > 5f, "Expected off-axis compound tensor to rotate principal axes");

            // Verify R * diag(moments) * R^T reconstructs the symmetric applied inertia tensor.
            Vector3 ax = axes * Vector3.right;
            Vector3 ay = axes * Vector3.up;
            Vector3 az = axes * Vector3.forward;
            var appliedField = typeof(Rigidbody).GetField("m_AppliedInertia", BindingFlags.NonPublic | BindingFlags.Instance);
            Assert.NotNull(appliedField);
            var applied = (Unbound.Box3D.B3.Matrix3)appliedField.GetValue(rb);
            Vector3 reconX = ax * (moments.x * ax.x) + ay * (moments.y * ay.x) + az * (moments.z * az.x);
            Vector3 reconY = ax * (moments.x * ax.y) + ay * (moments.y * ay.y) + az * (moments.z * az.y);
            Vector3 reconZ = ax * (moments.x * ax.z) + ay * (moments.y * ay.z) + az * (moments.z * az.z);
            Assert.True((reconX - applied.X).magnitude < 1e-3f, $"X mismatch: {reconX} vs {applied.X}");
            Assert.True((reconY - applied.Y).magnitude < 1e-3f, $"Y mismatch: {reconY} vs {applied.Y}");
            Assert.True((reconZ - applied.Z).magnitude < 1e-3f, $"Z mismatch: {reconZ} vs {applied.Z}");

            // Control: repeated ApplyMass calls must allocate 0 B and produce identical tensor/axes.
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 64; i++)
                rb.ApplyMass();
            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            Assert.Equal(0, allocDelta);
            Assert.Equal(moments, rb.inertiaTensor);
            Assert.Equal(axes, rb.inertiaTensorRotation);
        }

        [Fact]
        public void CollisionGetContactsList_GrowsWithDoublingHeadroom()
        {
            var collision = new Collision();
            collision.EnsureContactCapacity(8);
            collision.m_ContactCount = 5;
            var list = new List<ContactPoint>(4);
            Assert.Equal(5, collision.GetContacts(list));
            Assert.Equal(5, list.Count);
            Assert.True(list.Capacity >= 8, $"Expected doubling headroom >= 8, got {list.Capacity}");

            // Growing from 5 to 6..8 contacts should reuse the headroom with 0 B allocated.
            collision.m_ContactCount = 6;
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            int n6 = collision.GetContacts(list);
            collision.m_ContactCount = 8;
            int n8 = collision.GetContacts(list);
            long allocDelta = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            Assert.Equal(6, n6);
            Assert.Equal(8, n8);
            Assert.Equal(0, allocDelta);
        }
    }
}
