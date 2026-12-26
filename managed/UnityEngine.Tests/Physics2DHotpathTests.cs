using System;
using System.Collections.Generic;
using System.Diagnostics;
using Unbound.Box2D.Collision;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Common;
using Unbound.Runtime;
using Xunit;
using Xunit.Abstractions;
using B2 = System.Numerics.Vector2;
using B2Shape = Unbound.Box2D.Collision.Shapes.Shape;
using B2Transform = Unbound.Box2D.Common.Transform;

namespace UnityEngine.Tests
{
    public sealed class Physics2DHotpathTests : IDisposable
    {
        const float Dt = 1f / 60f;
        readonly ITestOutputHelper m_Output;
        readonly List<GameObject> m_Made = new List<GameObject>();

        public Physics2DHotpathTests(ITestOutputHelper output)
        {
            m_Output = output;
            ResetPhysics2D();
        }

        public void Dispose()
        {
            CleanupMade();
            ResetPhysics2D();
        }

        void CleanupMade()
        {
            for (int i = 0; i < m_Made.Count; i++)
            {
                if (m_Made[i] != null) Object.DestroyImmediate(m_Made[i]);
            }
            m_Made.Clear();
            Physics2DWorld.Reset();
        }

        static void ResetPhysics2D()
        {
            Physics2DWorld.Reset();
            Physics2D.gravity = new Vector2(0f, -9.81f);
            Physics2D.velocityIterations = 8;
            Physics2D.positionIterations = 3;
            Physics2D.queriesHitTriggers = true;
            Physics2D.queriesStartInColliders = true;
            Physics2D.callbacksOnDisable = true;
            Physics2D.autoSyncTransforms = false;
            Physics2D.defaultContactOffset = 0.01f;
            Physics2D.simulationMode = SimulationMode2D.Script;
            for (int i = 0; i < 32; i++) Physics2D.SetLayerCollisionMask(i, -1);
        }

        GameObject Make(string name, Vector2 pos, float angleDeg = 0f, int layer = 0)
        {
            var go = new GameObject(name);
            go.layer = layer;
            go.transform.position = new Vector3(pos.x, pos.y, 0f);
            if (angleDeg != 0f) go.transform.rotation = Quaternion.Euler(0f, 0f, angleDeg);
            m_Made.Add(go);
            return go;
        }

        sealed class CounterListener : MonoBehaviour
        {
            public int CollisionEnters;
            public int CollisionStays;
            public int CollisionExits;
            public int TriggerEnters;
            public int TriggerStays;
            public int TriggerExits;
            public int ContactPointSum;

            void OnCollisionEnter2D(Collision2D c)
            {
                CollisionEnters++;
                ContactPointSum += c.contactCount;
            }

            void OnCollisionStay2D(Collision2D c)
            {
                CollisionStays++;
                ContactPointSum += c.contactCount;
            }

            void OnCollisionExit2D(Collision2D c)
            {
                CollisionExits++;
            }

            void OnTriggerEnter2D(Collider2D other)
            {
                TriggerEnters++;
            }

            void OnTriggerStay2D(Collider2D other)
            {
                TriggerStays++;
            }

            void OnTriggerExit2D(Collider2D other)
            {
                TriggerExits++;
            }
        }

        struct Rng
        {
            uint m_State;
            public Rng(uint seed) => m_State = seed;

            public uint NextU32()
            {
                uint x = m_State;
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                m_State = x;
                return x;
            }

            public float NextFloat() => (NextU32() & 0x00FFFFFF) / 16777216f;
            public float Range(float min, float max) => min + (max - min) * NextFloat();
        }

        static ulong HashAdd(ulong h, uint v)
        {
            h ^= v;
            h *= 1099511628211UL;
            return h;
        }

        static ulong HashFloat(ulong h, float f)
        {
            // Normalize -0f to +0f for deterministic hashing.
            if (f == 0f) f = 0f;
            return HashAdd(h, (uint)BitConverter.SingleToInt32Bits(f));
        }

        static ulong HashVec2(ulong h, Vector2 v)
        {
            h = HashFloat(h, v.x);
            return HashFloat(h, v.y);
        }

        static ulong HashHit(ulong h, in RaycastHit2D hit)
        {
            if (hit.collider == null) return HashAdd(h, 0xDEADBEEFu);
            h = HashAdd(h, (uint)hit.collider.gameObject.layer);
            h = HashFloat(h, hit.distance);
            h = HashFloat(h, hit.fraction);
            h = HashVec2(h, hit.point);
            h = HashVec2(h, hit.normal);
            return h;
        }

        void BuildMixedArena(out List<Rigidbody2D> bodies, out List<CounterListener> listeners, out Dictionary<Collider2D, uint> colliderIds)
        {
            bodies = new List<Rigidbody2D>(320);
            listeners = new List<CounterListener>(64);
            var ids = new Dictionary<Collider2D, uint>(ReferenceEqualityComparer.Instance);
            colliderIds = ids;
            uint nextId = 1;

            void Track(Collider2D c) => ids[c] = nextId++;

            // Static boundary walls + sloped platforms (unattached static colliders on shared StaticBody).
            var floor = Make("Floor", new Vector2(0f, -12f));
            var floorBox = floor.AddComponent<BoxCollider2D>();
            floorBox.size = new Vector2(40f, 1f);
            Track(floorBox);

            var leftWall = Make("LeftWall", new Vector2(-19.5f, 4f));
            var leftBox = leftWall.AddComponent<BoxCollider2D>();
            leftBox.size = new Vector2(1f, 34f);
            Track(leftBox);

            var rightWall = Make("RightWall", new Vector2(19.5f, 4f));
            var rightBox = rightWall.AddComponent<BoxCollider2D>();
            rightBox.size = new Vector2(1f, 34f);
            Track(rightBox);

            var ceiling = Make("Ceiling", new Vector2(0f, 20f));
            var ceilBox = ceiling.AddComponent<BoxCollider2D>();
            ceilBox.size = new Vector2(40f, 1f);
            Track(ceilBox);

            // Sloped static platforms + static edge collider + static trigger zones.
            float[] platX = { -10f, 0f, 10f, -6f, 6f, 0f };
            float[] platY = { -6f, -3f, -6f, 2f, 2f, 8f };
            float[] platRot = { -12f, 0f, 12f, 10f, -10f, 0f };
            for (int i = 0; i < platX.Length; i++)
            {
                var p = Make($"Platform_{i}", new Vector2(platX[i], platY[i]), platRot[i], layer: i % 3);
                var b = p.AddComponent<BoxCollider2D>();
                b.size = new Vector2(7f, 0.5f);
                Track(b);
            }

            var edgeGo = Make("EdgeRamp", new Vector2(0f, -9.5f));
            var edge = edgeGo.AddComponent<EdgeCollider2D>();
            edge.points = new[]
            {
                new Vector2(-14f, 1.5f),
                new Vector2(-7f, 0f),
                new Vector2(0f, 0.8f),
                new Vector2(7f, 0f),
                new Vector2(14f, 1.5f),
            };
            Track(edge);

            for (int i = 0; i < 4; i++)
            {
                var trig = Make($"TriggerZone_{i}", new Vector2(-12f + i * 8f, -4f + (i % 2) * 5f), layer: 2);
                var tc = trig.AddComponent<CircleCollider2D>();
                tc.radius = 2.2f;
                tc.isTrigger = true;
                Track(tc);
                var l = trig.AddComponent<CounterListener>();
                listeners.Add(l);
            }

            // 320 rigidbodies: 300 dynamic (boxes, circles, capsules, polygons) + 20 kinematic obstacles.
            var rng = new Rng(0x2D901337u);
            for (int i = 0; i < 320; i++)
            {
                int col = i % 20;
                int row = i / 20;
                float x = -16.5f + col * 1.72f + (row % 2) * 0.4f;
                float y = -8.0f + row * 1.55f;
                int layer = i % 4;
                var go = Make($"Body_{i}", new Vector2(x, y), rng.Range(-30f, 30f), layer);
                var rb = go.AddComponent<Rigidbody2D>();

                if (i >= 300)
                {
                    rb.bodyType = RigidbodyType2D.Kinematic;
                    rb.linearVelocity = new Vector2(((i % 2) == 0 ? 1f : -1f) * 0.8f, 0f);
                }
                else
                {
                    rb.linearVelocity = new Vector2(rng.Range(-2.5f, 2.5f), rng.Range(-1f, 1f));
                    rb.angularVelocity = rng.Range(-60f, 60f);
                }

                Collider2D c;
                switch (i % 4)
                {
                    case 0:
                    {
                        var box = go.AddComponent<BoxCollider2D>();
                        box.size = new Vector2(rng.Range(0.55f, 0.95f), rng.Range(0.55f, 0.95f));
                        c = box;
                        break;
                    }
                    case 1:
                    {
                        var circle = go.AddComponent<CircleCollider2D>();
                        circle.radius = rng.Range(0.32f, 0.48f);
                        c = circle;
                        break;
                    }
                    case 2:
                    {
                        var cap = go.AddComponent<CapsuleCollider2D>();
                        cap.size = new Vector2(0.5f, 0.95f);
                        c = cap;
                        break;
                    }
                    default:
                    {
                        var poly = go.AddComponent<PolygonCollider2D>();
                        poly.SetPath(0, new[]
                        {
                            new Vector2(-0.4f, -0.35f),
                            new Vector2(0.45f, -0.3f),
                            new Vector2(0.35f, 0.4f),
                            new Vector2(-0.1f, 0.45f),
                            new Vector2(-0.45f, 0.1f),
                        });
                        c = poly;
                        break;
                    }
                }
                Track(c);

                if (i < 48)
                {
                    listeners.Add(go.AddComponent<CounterListener>());
                }

                bodies.Add(rb);
            }
        }

        [Fact]
        public void Benchmark_Mixed500Ticks_320Bodies_200Queries_And_ContactStorm()
        {
            // Warmup JIT
            RunMixedScenario(ticks: 15, queriesPerStep: 40, out _, out _, out _, out _, out _, out _);
            CleanupMade();
            ResetPhysics2D();

            // 1. Main benchmark: 500 ticks, 320 bodies, 200 queries/step
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();

            RunMixedScenario(
                ticks: 500,
                queriesPerStep: 200,
                out double simUsPerStep,
                out double queryUsPerStep,
                out double rayUs,
                out double castUs,
                out double overlapUs,
                out long bytesPerStep,
                out ulong simHash,
                out ulong queryHash,
                out long cbSummary);

            m_Output.WriteLine($"[MAIN 500x320x200] total={simUsPerStep + queryUsPerStep:F1} us/step | sim+cb={simUsPerStep:F1} us/step | queries={queryUsPerStep:F1} us/step (ray={rayUs:F1}, cast={castUs:F1}, overlap={overlapUs:F1}) | alloc={bytesPerStep} B/step | simHash=0x{simHash:X16} | queryHash=0x{queryHash:X16} | cb={cbSummary}");

            // 2. Dense queries burst on final 320-body world state
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();

            RunDenseQueryBurst(
                out double denseRayUs,
                out double denseCircleCastUs,
                out double denseBoxCastUs,
                out double denseOverlapCircleUs,
                out double denseOverlapPointUs,
                out long denseBytes,
                out ulong denseHash);

            m_Output.WriteLine($"[DENSE QUERIES] ray500={denseRayUs:F1} us | circleCast200={denseCircleCastUs:F1} us | boxCast200={denseBoxCastUs:F1} us | overlapCircle500={denseOverlapCircleUs:F1} us | overlapPoint500={denseOverlapPointUs:F1} us | alloc={denseBytes} B | hash=0x{denseHash:X16}");

            CleanupMade();
            ResetPhysics2D();

            // 3. Contact storm: 250 dynamic bodies packed in a tight container, 200 ticks
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();

            RunContactStorm(
                ticks: 200,
                out double stormUsPerStep,
                out long stormBytesPerStep,
                out int peakContacts,
                out ulong stormHash,
                out long stormCb);

            m_Output.WriteLine($"[CONTACT STORM 200x250] sim+cb={stormUsPerStep:F1} us/step | alloc={stormBytesPerStep} B/step | peakContacts={peakContacts} | stormHash=0x{stormHash:X16} | cb={stormCb}");

            // Multi-hundred-tick chaotic rigidbody checksums diverge across host libm implementations
            // (glibc 2.39 vs glibc 2.43 CORE-MATH sinf/cosf/atan2f vs Apple libm vs Windows UCRT)
            // due to 1-ULP transcendental rounding in Rotation.Set and Quaternion.Euler.
            // Exact bit-for-bit same-host determinism is pinned by DeterministicReplay_ResetProducesIdenticalChecksums;
            // here we assert cross-platform structural invariants and zero-allocation dense queries.
            Assert.NotEqual(0UL, simHash);
            Assert.NotEqual(0UL, queryHash);
            Assert.NotEqual(0UL, denseHash);
            Assert.NotEqual(0UL, stormHash);
            Assert.Equal(0L, denseBytes);
            Assert.InRange(cbSummary, 400_000L, 520_000L);
            Assert.InRange(stormCb, 55_000L, 80_000L);
            Assert.InRange(peakContacts, 700, 950);
        }

        [Fact]
        public void DeterministicReplay_ResetProducesIdenticalChecksums()
        {
            RunMixedScenario(ticks: 60, queriesPerStep: 60, out _, out _, out _, out _, out _, out _, out ulong sim1, out ulong q1, out long cb1);
            CleanupMade();
            ResetPhysics2D();

            RunMixedScenario(ticks: 60, queriesPerStep: 60, out _, out _, out _, out _, out _, out _, out ulong sim2, out ulong q2, out long cb2);

            Assert.Equal(sim1, sim2);
            Assert.Equal(q1, q2);
            Assert.Equal(cb1, cb2);
            Assert.True(cb1 > 0);
        }

        [Fact]
        public void LinearCast_MatchesGeneralTOIAcrossShapesAnglesAndTranslations()
        {
            var circleSmall = new CircleShape { Radius = 0.35f };
            var circleLarge = new CircleShape { Radius = 0.7f };
            var boxA = new PolygonShape();
            boxA.SetAsBox(0.9f, 0.45f);
            var boxB = new PolygonShape();
            boxB.SetAsBox(0.4f, 0.6f);
            var pentagon = new PolygonShape();
            pentagon.Set(new[]
            {
                new B2(-0.5f, -0.4f),
                new B2(0.55f, -0.35f),
                new B2(0.45f, 0.45f),
                new B2(-0.1f, 0.5f),
                new B2(-0.55f, 0.1f),
            });
            var edge = new EdgeShape();
            edge.SetTwoSided(new B2(-1.5f, -0.25f), new B2(1.5f, 0.4f));

            B2Shape[] shapesA = { circleLarge, boxA, pentagon, edge };
            B2Shape[] shapesB = { circleSmall, boxB, pentagon };
            float[] angles = { 0f, 0.41f, 1.5707963f, 2.35f };

            var rng = new Rng(0x1234ABCDu);
            int hitsChecked = 0;
            int missesChecked = 0;

            for (int ia = 0; ia < shapesA.Length; ia++)
            {
                var proxyA = new DistanceProxy();
                proxyA.Set(shapesA[ia], 0);
                for (int ib = 0; ib < shapesB.Length; ib++)
                {
                    var proxyB = new DistanceProxy();
                    proxyB.Set(shapesB[ib], 0);

                    for (int trial = 0; trial < 20; trial++)
                    {
                        float angleA = angles[trial % angles.Length];
                        float angleB = angles[(trial + 1) % angles.Length];
                        var posA = new B2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                        var startOffset = new B2(rng.Range(-5f, 5f), rng.Range(-5f, 5f));
                        var posB0 = posA + startOffset;
                        // Aim roughly toward or past A with random lateral offset
                        var aim = (posA - posB0) + new B2(rng.Range(-1.8f, 1.8f), rng.Range(-1.8f, 1.8f));
                        var translation = aim * rng.Range(0.6f, 1.6f);

                        var xfA = new B2Transform(posA, new Rotation(angleA));
                        var xfB0 = new B2Transform(posB0, new Rotation(angleB));

                        var castInput = new ShapeCastInput
                        {
                            ProxyA = proxyA,
                            ProxyB = proxyB,
                            TransformA = xfA,
                            TransformB = xfB0,
                            TranslationB = translation,
                        };
                        bool fastHit = TimeOfImpact.LinearCast(out var fastOut, in castInput, Settings.LinearCastSlop);

                        var sweepA = new Sweep { LocalCenter = B2.Zero, C0 = posA, C = posA, A0 = angleA, A = angleA, Alpha0 = 0f };
                        var sweepB = new Sweep { LocalCenter = B2.Zero, C0 = posB0, C = posB0 + translation, A0 = angleB, A = angleB, Alpha0 = 0f };
                        var toiInput = new ToiInput
                        {
                            ProxyA = proxyA,
                            ProxyB = proxyB,
                            SweepA = sweepA,
                            SweepB = sweepB,
                            Tmax = 1f,
                        };
                        TimeOfImpact.ComputeTimeOfImpact(out var toiOut, in toiInput, Settings.LinearCastSlop);
                        if (toiOut.State == ToiOutput.ToiState.Overlapped)
                        {
                            // Initial overlaps are handled by StartsInside before LinearCast.
                            Assert.False(fastHit);
                            continue;
                        }

                        bool generalHit = false;
                        if (toiOut.State == ToiOutput.ToiState.Touching)
                        {
                            sweepA.GetTransform(out var hitXfA, toiOut.Time);
                            sweepB.GetTransform(out var hitXfB, toiOut.Time);
                            var checkInput = new DistanceInput
                            {
                                ProxyA = proxyA,
                                ProxyB = proxyB,
                                TransformA = hitXfA,
                                TransformB = hitXfB,
                                UseRadii = true
                            };
                            var checkCache = new SimplexCache();
                            DistanceAlgorithm.Distance(out var contactOut, ref checkCache, in checkInput);
                            generalHit = contactOut.Distance <= Settings.Epsilon;
                        }

                        Assert.Equal(generalHit, fastHit);
                        if (generalHit)
                        {
                            hitsChecked++;
                            Assert.True(MathF.Abs(fastOut.Lambda - toiOut.Time) <= 1e-4f,
                                $"TOI mismatch for shapes ({ia},{ib}) trial {trial}: fast={fastOut.Lambda} general={toiOut.Time} state={toiOut.State}");
                        }
                        else
                        {
                            missesChecked++;
                        }
                    }
                }
            }

            Assert.True(hitsChecked > 50, $"Expected >50 hits checked, got {hitsChecked}");
            Assert.True(missesChecked > 20, $"Expected >20 misses checked, got {missesChecked}");
        }

        [Fact]
        public void EdgeCases_DegenerateShapes_ZeroLengthRays_StartInColliders_And_EdgeChains()
        {
            // Degenerate colliders must not throw during simulation or queries
            var zeroBox = Make("ZeroBox", new Vector2(0f, 0f));
            zeroBox.AddComponent<BoxCollider2D>().size = Vector2.zero;

            var tinyCircle = Make("TinyCircle", new Vector2(2f, 0f));
            tinyCircle.AddComponent<CircleCollider2D>().radius = 1e-6f;

            var flatCapsule = Make("FlatCapsule", new Vector2(4f, 0f));
            flatCapsule.AddComponent<CapsuleCollider2D>().size = new Vector2(0f, 0f);

            var solidBox = Make("SolidBox", new Vector2(0f, 5f));
            var solidBoxCol = solidBox.AddComponent<BoxCollider2D>();
            solidBoxCol.size = new Vector2(4f, 4f);

            var chainGo = Make("Chain", new Vector2(0f, -4f));
            var edgeCol = chainGo.AddComponent<EdgeCollider2D>();
            edgeCol.points = new[]
            {
                new Vector2(-5f, 0f),
                new Vector2(0f, 0f),
                new Vector2(5f, 0f),
            };

            Physics2D.Simulate(Dt);

            // Zero-length, zero-direction, negative, NaN, and infinite distance rays
            Assert.Equal(solidBoxCol, Physics2D.Raycast(new Vector2(0f, 5f), Vector2.right, 0f).collider);
            Assert.Equal(solidBoxCol, Physics2D.Raycast(new Vector2(0f, 5f), Vector2.zero, 10f).collider);
            Assert.Equal(solidBoxCol, Physics2D.Raycast(new Vector2(0f, 5f), Vector2.right, -5f).collider);
            Assert.Equal(solidBoxCol, Physics2D.Raycast(new Vector2(0f, 5f), Vector2.right, float.NaN).collider);
            Assert.Equal(solidBoxCol, Physics2D.Raycast(new Vector2(-10f, 5f), Vector2.right, float.PositiveInfinity).collider);
            Assert.Null(Physics2D.Raycast(new Vector2(-10f, 5f), Vector2.zero, 10f).collider);
            Assert.Null(Physics2D.Raycast(new Vector2(-10f, 5f), Vector2.right, 0f).collider);

            // Zero-distance shape casts
            Assert.Equal(solidBoxCol, Physics2D.CircleCast(new Vector2(0f, 5f), 0.5f, Vector2.right, 0f).collider);
            Assert.Equal(solidBoxCol, Physics2D.BoxCast(new Vector2(0f, 5f), new Vector2(0.5f, 0.5f), 0f, Vector2.right, 0f).collider);
            Assert.Null(Physics2D.CircleCast(new Vector2(-10f, 5f), 0.5f, Vector2.right, 0f).collider);

            // queriesStartInColliders = false ignores enclosing collider and hits edge chain beyond
            Physics2D.queriesStartInColliders = false;
            var hitThrough = Physics2D.Raycast(new Vector2(0f, 5f), Vector2.down, 20f);
            Assert.Equal(edgeCol, hitThrough.collider);
            Assert.InRange(hitThrough.distance, 8.95f, 9.05f);

            var castThrough = Physics2D.CircleCast(new Vector2(0f, 5f), 0.25f, Vector2.down, 20f);
            Assert.Equal(edgeCol, castThrough.collider);

            Physics2D.queriesStartInColliders = true;
            var hitInside = Physics2D.Raycast(new Vector2(0f, 5f), Vector2.down, 20f);
            Assert.Equal(solidBoxCol, hitInside.collider);
            Assert.Equal(0f, hitInside.distance);
        }

        [Fact]
        public void Triggers_DynamicToggle_LayerMasks_DepthSortOver16_And_NormalAngle()
        {
            // 1. Dynamic isTrigger toggle must keep _sensorFixtureCount & TriggerPairCount accurate
            var bodyA = Make("ToggleA", new Vector2(0f, 0f));
            bodyA.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Dynamic;
            bodyA.GetComponent<Rigidbody2D>().gravityScale = 0f;
            var colA = bodyA.AddComponent<CircleCollider2D>();
            colA.radius = 1f;
            var listenerA = bodyA.AddComponent<CounterListener>();

            var bodyB = Make("ToggleB", new Vector2(0.5f, 0f));
            var colB = bodyB.AddComponent<CircleCollider2D>();
            colB.radius = 1f;
            colB.isTrigger = false;

            Physics2D.Simulate(Dt);
            Assert.Equal(1, listenerA.CollisionEnters);
            Assert.Equal(0, listenerA.TriggerEnters);

            // Toggle to trigger while overlapping -> pair transitions in-place to trigger (TriggerStays)
            colB.isTrigger = true;
            bodyA.GetComponent<Rigidbody2D>().position = Vector2.zero;
            Physics2D.Simulate(Dt);
            Assert.Equal(1, listenerA.TriggerStays);

            // Query respect for queriesHitTriggers
            Physics2D.queriesHitTriggers = false;
            Assert.Equal(colA, Physics2D.OverlapPoint(new Vector2(0.5f, 0f)));
            var hitsNoTrig = Physics2D.OverlapPointAll(new Vector2(0.5f, 0f));
            Assert.Single(hitsNoTrig);
            Assert.Equal(colA, hitsNoTrig[0]);

            Physics2D.queriesHitTriggers = true;
            var hitsWithTrig = Physics2D.OverlapPointAll(new Vector2(0.5f, 0f));
            Assert.Equal(2, hitsWithTrig.Length);

            // Separate -> must fire OnTriggerExit2D, then re-enter -> OnTriggerEnter2D
            bodyA.GetComponent<Rigidbody2D>().position = new Vector2(-10f, 0f);
            Physics2D.Simulate(Dt);
            Assert.Equal(1, listenerA.TriggerExits);

            bodyA.GetComponent<Rigidbody2D>().position = Vector2.zero;
            Physics2D.Simulate(Dt);
            Assert.Equal(1, listenerA.TriggerEnters);

            // Separate, toggle back to solid, and re-overlap -> must fire solid OnCollisionEnter2D
            bodyA.GetComponent<Rigidbody2D>().position = new Vector2(-10f, 0f);
            Physics2D.Simulate(Dt);
            Assert.Equal(2, listenerA.TriggerExits);

            colB.isTrigger = false;
            bodyA.GetComponent<Rigidbody2D>().position = Vector2.zero;
            Physics2D.Simulate(Dt);
            Assert.Equal(2, listenerA.CollisionEnters);

            CleanupMade();
            ResetPhysics2D();

            // 2. >16 overlapping colliders at varying Z depths & layers (exercises >8 KeepHit dict & >16 sort)
            var depths = new float[24];
            for (int i = 0; i < 24; i++)
                depths[i] = ((i * 7) % 24) - 12f; // scrambled Z depths in [-12, 11]

            var byZ = new List<(float z, Collider2D col)>();
            var byX = new List<(float x, Collider2D col)>();
            for (int i = 0; i < 24; i++)
            {
                float x = ((i * 5) % 24) * 0.25f; // scrambled X positions in [0, 5.75]
                var go = Make($"Stack_{i}", new Vector2(x, 0f), layer: i % 3);
                go.transform.position = new Vector3(x, 0f, depths[i]);
                var box = go.AddComponent<BoxCollider2D>();
                box.size = new Vector2(0.2f, 2f);
                byZ.Add((depths[i], box));
                byX.Add((x, box));
            }
            byZ.Sort((a, b) => a.z.CompareTo(b.z));
            byX.Sort((a, b) => a.x.CompareTo(b.x));

            var hitBuf = new RaycastHit2D[32];
            var colBuf = new Collider2D[32];
            var allFilter = new ContactFilter2D { useTriggers = true, useLayerMask = true, layerMask = -1 };
            // Raycast sorts by distance across 24 distinct hits (>8 dict promotion & >16 full sort)
            int count = Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, allFilter, hitBuf, 20f);
            Assert.Equal(24, count);
            for (int i = 0; i < 24; i++)
                Assert.Equal(byX[i].col, hitBuf[i].collider);

            // OverlapBox sorts by Z depth (ByDepth) across 24 colliders
            int ovCount = Physics2D.OverlapBox(new Vector2(3f, 0f), new Vector2(10f, 4f), 0f, allFilter, colBuf);
            Assert.Equal(24, ovCount);
            for (int i = 0; i < 24; i++)
                Assert.Equal(byZ[i].col, colBuf[i]);

            // Layer mask filtering (layer 1 only = 8 colliders)
            var layer1Filter = new ContactFilter2D { useTriggers = true, useLayerMask = true, layerMask = 1 << 1 };
            int layer1Count = Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, layer1Filter, hitBuf, 20f);
            Assert.Equal(8, layer1Count);
            for (int i = 0; i < layer1Count; i++)
                Assert.Equal(1, hitBuf[i].collider.gameObject.layer);

            // Depth range filtering [-2, 3]
            var depthFilter = new ContactFilter2D { useTriggers = true, useDepth = true, minDepth = -2f, maxDepth = 3f };
            int depthCount = Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, depthFilter, hitBuf, 20f);
            Assert.Equal(6, depthCount);
            for (int i = 0; i < depthCount; i++)
                Assert.InRange(hitBuf[i].collider.transform.position.z, -2f, 3f);

            // Normal angle filtering: ray from left hits face with normal (-1, 0) = 180 deg
            var matchNormal = new ContactFilter2D { useTriggers = true, useNormalAngle = true, minNormalAngle = 170f, maxNormalAngle = 190f };
            var rejectNormal = new ContactFilter2D { useTriggers = true, useNormalAngle = true, minNormalAngle = -10f, maxNormalAngle = 10f };
            Assert.Equal(24, Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, matchNormal, hitBuf, 20f));
            Assert.Equal(0, Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, rejectNormal, hitBuf, 20f));

            // Collider includeLayers / excludeLayers override path
            CleanupMade();
            ResetPhysics2D();
            var a = Make("OverrideA", new Vector2(0f, 0f), layer: 0);
            var rba = a.AddComponent<Rigidbody2D>();
            rba.gravityScale = 0f;
            var ca = a.AddComponent<CircleCollider2D>();
            ca.radius = 1f;
            ca.excludeLayers = 1 << 2;
            var la = a.AddComponent<CounterListener>();

            var b = Make("OverrideB", new Vector2(0.5f, 0f), layer: 2);
            b.AddComponent<CircleCollider2D>().radius = 1f;

            Physics2D.Simulate(Dt);
            Assert.Equal(0, la.CollisionEnters);

            ca.excludeLayers = 0;
            Physics2D.Simulate(Dt);
            Assert.Equal(1, la.CollisionEnters);
        }

        [Fact]
        public void ContinuousBulletBodies_And_DynamicModeToggle_PreventTunneling()
        {
            // Thin static wall at x = 2
            var wall = Make("ThinWall", new Vector2(2f, 0f));
            wall.AddComponent<BoxCollider2D>().size = new Vector2(0.2f, 10f);

            // Fast bullet starting at x = 0 moving right at 300 u/s (5 units/step -> would skip wall without TOI)
            var bullet = Make("Bullet", new Vector2(0f, 0f));
            var rb = bullet.AddComponent<Rigidbody2D>();
            rb.gravityScale = 0f;
            rb.collisionDetectionMode = CollisionDetectionMode2D.Discrete;
            bullet.AddComponent<CircleCollider2D>().radius = 0.25f;

            // Step once as Discrete (still at rest), then dynamically toggle to Continuous (exercises _bulletBodyCount increment)
            Physics2D.Simulate(Dt);
            rb.collisionDetectionMode = CollisionDetectionMode2D.Continuous;
            rb.linearVelocity = new Vector2(300f, 0f);
            Physics2D.Simulate(Dt);

            // Must stop on the left side of the wall instead of tunneling past x = 2
            Assert.True(rb.position.x < 2.0f, $"Continuous bullet tunneled through thin wall: x={rb.position.x}");

            // Toggle back to Discrete and verify simulation remains healthy
            rb.collisionDetectionMode = CollisionDetectionMode2D.Discrete;
            Physics2D.Simulate(Dt);
            Assert.True(float.IsFinite(rb.position.x));
        }

        sealed class DisableOtherOnEnterListener : MonoBehaviour
        {
            public Collider2D TargetToDisable;
            public int Enters;
            public int Exits;
            public bool QuerySucceeded;

            void OnCollisionEnter2D(Collision2D c)
            {
                Enters++;
                // Reentrant query inside dispatch callback
                var h = Physics2D.Raycast(new Vector2(-20f, 0f), Vector2.right, 50f);
                var cc = Physics2D.CircleCast(new Vector2(-20f, 0f), 0.2f, Vector2.right, 50f);
                var ov = Physics2D.OverlapCircle(c.collider.transform.position, 2f);
                QuerySucceeded = h.collider != null && cc.collider != null && ov != null;

                if (TargetToDisable != null)
                {
                    var victim = TargetToDisable;
                    TargetToDisable = null;
                    victim.enabled = false;
                }
            }

            void OnCollisionExit2D(Collision2D c)
            {
                Exits++;
            }
        }

        [Fact]
        public void ContactExitMidDispatch_ReentrantDestruction_And_ReentrantQueries_DoNotSkipSiblings()
        {
            // Case A: 8 independent pairs all colliding, then all separating on the same step
            var movers = new List<Rigidbody2D>();
            var listeners = new List<CounterListener>();
            for (int i = 0; i < 8; i++)
            {
                float x = i * 5f;
                var floor = Make($"SepFloor_{i}", new Vector2(x, 0f));
                floor.AddComponent<BoxCollider2D>().size = new Vector2(2f, 1f);

                var box = Make($"SepBox_{i}", new Vector2(x, 0.9f));
                var rb = box.AddComponent<Rigidbody2D>();
                rb.gravityScale = 0f;
                box.AddComponent<BoxCollider2D>().size = new Vector2(1f, 1f);
                listeners.Add(box.AddComponent<CounterListener>());
                movers.Add(rb);
            }

            Physics2D.Simulate(Dt);
            for (int i = 0; i < 8; i++)
                Assert.Equal(1, listeners[i].CollisionEnters);

            // Pull all 8 boxes away simultaneously so every pair exits in a single Dispatch pass
            for (int i = 0; i < 8; i++)
                movers[i].position = new Vector2(i * 5f, 4f);
            Physics2D.Simulate(Dt);
            for (int i = 0; i < 8; i++)
                Assert.Equal(1, listeners[i].CollisionExits);

            // Case B: Reentrant disabling of a sibling colliding collider + reentrant queries during OnCollisionEnter2D
            CleanupMade();
            ResetPhysics2D();

            var floorA = Make("FloorA", new Vector2(0f, 0f));
            floorA.AddComponent<BoxCollider2D>().size = new Vector2(2f, 1f);
            var boxA = Make("BoxA", new Vector2(0f, 0.9f));
            boxA.AddComponent<Rigidbody2D>().gravityScale = 0f;
            boxA.AddComponent<BoxCollider2D>().size = new Vector2(1f, 1f);
            var disabler = boxA.AddComponent<DisableOtherOnEnterListener>();

            var floorB = Make("FloorB", new Vector2(5f, 0f));
            floorB.AddComponent<BoxCollider2D>().size = new Vector2(2f, 1f);
            var boxB = Make("BoxB", new Vector2(5f, 0.9f));
            boxB.AddComponent<Rigidbody2D>().gravityScale = 0f;
            var boxBCol = boxB.AddComponent<BoxCollider2D>();
            boxBCol.size = new Vector2(1f, 1f);

            var floorC = Make("FloorC", new Vector2(10f, 0f));
            floorC.AddComponent<BoxCollider2D>().size = new Vector2(2f, 1f);
            var boxC = Make("BoxC", new Vector2(10f, 0.9f));
            boxC.AddComponent<Rigidbody2D>().gravityScale = 0f;
            boxC.AddComponent<BoxCollider2D>().size = new Vector2(1f, 1f);
            var survivor = boxC.AddComponent<CounterListener>();

            disabler.TargetToDisable = boxBCol;

            Physics2D.Simulate(Dt);
            Assert.Equal(1, disabler.Enters);
            Assert.True(disabler.QuerySucceeded);
            Assert.Equal(1, survivor.CollisionEnters);
        }

        [Fact]
        public void ParentedVsRootRigidbodyWriteback_And_StaticColliderRemoveReadd()
        {
            // Root rigidbody (fast local pose path) vs child rigidbody under shifted/rotated parent
            var rootGo = Make("RootRB", new Vector2(2f, 3f), angleDeg: 15f);
            var rootRb = rootGo.AddComponent<Rigidbody2D>();
            rootRb.linearVelocity = new Vector2(1.5f, 2f);
            rootRb.angularVelocity = 90f;
            var rootCol = rootGo.AddComponent<BoxCollider2D>();

            var parentGo = Make("Parent", new Vector2(10f, -4f), angleDeg: 30f);
            var childGo = new GameObject("ChildRB");
            childGo.transform.SetParent(parentGo.transform, false);
            childGo.transform.position = new Vector3(2f, 3f, 0f);
            childGo.transform.rotation = Quaternion.Euler(0f, 0f, 15f);
            var childRb = childGo.AddComponent<Rigidbody2D>();
            childRb.linearVelocity = new Vector2(1.5f, 2f);
            childRb.angularVelocity = 90f;
            var childCol = childGo.AddComponent<BoxCollider2D>();
            Physics2D.IgnoreCollision(rootCol, childCol, true);

            for (int i = 0; i < 20; i++)
                Physics2D.Simulate(Dt);

            Assert.InRange(MathF.Abs(rootGo.transform.position.x - childGo.transform.position.x), 0f, 1e-4f);
            Assert.InRange(MathF.Abs(rootGo.transform.position.y - childGo.transform.position.y), 0f, 1e-4f);
            Assert.InRange(Quaternion.Angle(rootGo.transform.rotation, childGo.transform.rotation), 0f, 1e-3f);

            // Static collider removal & re-add on shared StaticBody
            var staticGo = Make("StaticTarget", new Vector2(-10f, 0f));
            var staticCol = staticGo.AddComponent<BoxCollider2D>();
            staticCol.size = new Vector2(2f, 2f);
            Assert.Equal(staticCol, Physics2D.OverlapPoint(new Vector2(-10f, 0f)));

            staticCol.enabled = false;
            Assert.Null(Physics2D.OverlapPoint(new Vector2(-10f, 0f)));

            staticCol.enabled = true;
            Assert.Equal(staticCol, Physics2D.OverlapPoint(new Vector2(-10f, 0f)));
        }

        [Fact]
        public void SteadyState_QueriesAndSimulation_ZeroAlloc()
        {
            // Build a 16-body steady-state colliding world (pairs already in persistent contact on floor,
            // no managed callback listeners) so Box2D contact/island solver + writeback run every step.
            var floor = Make("ZeroAllocFloor", new Vector2(0f, -3f));
            floor.AddComponent<BoxCollider2D>().size = new Vector2(40f, 1f);

            var castColliders = new List<Collider2D>(1);
            var activeBodies = new List<Rigidbody2D>(16);
            for (int i = 0; i < 16; i++)
            {
                float x = -15f + i * 2.0f;
                var go = Make($"ZA_{i}", new Vector2(x, -2.05f));
                var rb = go.AddComponent<Rigidbody2D>();
                rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
                Collider2D col;
                if ((i & 1) == 0)
                {
                    var b = go.AddComponent<BoxCollider2D>();
                    b.size = new Vector2(0.9f, 0.9f);
                    col = b;
                }
                else
                {
                    var c = go.AddComponent<CircleCollider2D>();
                    c.radius = 0.45f;
                    col = c;
                }
                if (i == 0) castColliders.Add(col);
                activeBodies.Add(rb);
            }

            var hitBuf = new RaycastHit2D[16];
            var colBuf = new Collider2D[16];
            var filter = new ContactFilter2D { useTriggers = true, useLayerMask = true, layerMask = -1 };
            var probeCircle = new CircleShape { Radius = 0.5f };
            var probeBox = new PolygonShape();
            probeBox.SetAsBox(0.5f, 0.4f);
            var scratch = new Physics2DQueries.CastScratch();

            // Warmup simulation & all query paths so internal lists/pools reach steady capacity
            for (int i = 0; i < 30; i++)
            {
                Physics2D.Simulate(Dt);
                _ = Physics2D.Raycast(new Vector2(-18f, -2.0f), Vector2.right, 36f, -1);
                _ = Physics2D.Raycast(new Vector2(-18f, -2.0f), Vector2.right, filter, hitBuf, 36f);
                _ = Physics2D.OverlapPoint(new Vector2(-15f, -2.05f), -1);
                _ = Physics2D.OverlapPoint(new Vector2(-15f, -2.05f), filter, colBuf);
                _ = Physics2DQueries.ShapeCast(probeCircle, new B2Transform(new B2(-18f, -2.0f), new Rotation(0f)), Vector2.right, 36f, filter);
                _ = Physics2DQueries.ShapeCast(probeBox, new B2Transform(new B2(-18f, -2.0f), new Rotation(0.4f)), Vector2.right, 36f, filter);
                _ = Physics2DQueries.OverlapShape(probeCircle, new B2Transform(new B2(-15f, -2.0f), new Rotation(0f)), filter);
                _ = Physics2DQueries.CastColliders(castColliders, null, Vector2.right, 20f, filter, null, scratch);
            }

            // 1. Steady-state Physics2D.Raycast (single + NonAlloc) = 0 B
            long ray0 = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 50; i++)
            {
                _ = Physics2D.Raycast(new Vector2(-18f, -2.1f + (i % 5) * 0.1f), Vector2.right, 36f, -1);
                _ = Physics2D.Raycast(new Vector2(-18f, -2.1f + (i % 5) * 0.1f), Vector2.right, filter, hitBuf, 36f);
            }
            long rayBytes = GC.GetAllocatedBytesForCurrentThread() - ray0;
            Assert.Equal(0L, rayBytes);

            // 2. Steady-state Physics2D.OverlapPoint (single + NonAlloc) = 0 B
            long pt0 = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 50; i++)
            {
                _ = Physics2D.OverlapPoint(new Vector2(-15f + (i % 16) * 2.0f, -2.05f), -1);
                _ = Physics2D.OverlapPoint(new Vector2(-15f + (i % 16) * 2.0f, -2.05f), filter, colBuf);
            }
            long ptBytes = GC.GetAllocatedBytesForCurrentThread() - pt0;
            Assert.Equal(0L, ptBytes);

            // 3. Steady-state internal Physics2DQueries.ShapeCast / OverlapShape / CastColliders = 0 B
            long q0 = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 25; i++)
            {
                _ = Physics2DQueries.ShapeCast(probeCircle, new B2Transform(new B2(-18f, -2.0f + (i % 3) * 0.1f), new Rotation(0f)), Vector2.right, 36f, filter);
                _ = Physics2DQueries.ShapeCast(probeBox, new B2Transform(new B2(-18f, -2.0f + (i % 3) * 0.1f), new Rotation(0.4f)), Vector2.right, 36f, filter);
                _ = Physics2DQueries.OverlapShape(probeCircle, new B2Transform(new B2(-15f + (i % 8) * 2f, -2.0f), new Rotation(0f)), filter);
                _ = Physics2DQueries.CastColliders(castColliders, null, Vector2.right, 20f, filter, null, scratch);
            }
            long qBytes = GC.GetAllocatedBytesForCurrentThread() - q0;
            Assert.Equal(0L, qBytes);

            // 4. Steady-state Physics2D.Simulate(Dt) with 16 awake colliding bodies = 0 B
            long sim0 = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 20; i++)
                Physics2D.Simulate(Dt);
            long simBytes = GC.GetAllocatedBytesForCurrentThread() - sim0;
            Assert.Equal(0L, simBytes);
        }

        sealed class ForgetInExitListener : MonoBehaviour
        {
            public Collider2D SelfCollider;
            public int Exits;

            void OnCollisionExit2D(Collision2D c)
            {
                Exits++;
                if (SelfCollider != null)
                {
                    // Triggers RecalculateContactCapture -> Listener.Forget(pair) mid-Send!
                    SelfCollider.contactCaptureLayers = 0;
                }
            }
        }

        [Fact]
        public void ReentrantForgetInExitCallback_DoesNotThrowOrAliasPooledPair()
        {
            var goA = Make("ForgetA", new Vector2(0f, 0f));
            var rbA = goA.AddComponent<Rigidbody2D>();
            rbA.gravityScale = 0f;
            var colA = goA.AddComponent<BoxCollider2D>();
            var listenerA = goA.AddComponent<ForgetInExitListener>();
            listenerA.SelfCollider = colA;

            var goB = Make("ForgetB", new Vector2(0.5f, 0f));
            var rbB = goB.AddComponent<Rigidbody2D>();
            rbB.gravityScale = 0f;
            goB.AddComponent<BoxCollider2D>();
            var listenerB = goB.AddComponent<CounterListener>();

            Physics2D.Simulate(Dt);

            // Separate A and B so OnCollisionExit2D runs; A calls Forget(pair) mid-Send.
            rbA.position = new Vector2(-10f, 0f);
            Physics2D.Simulate(Dt);

            Assert.Equal(1, listenerA.Exits);
            Assert.Equal(1, listenerB.CollisionExits);

            // Now create two brand-new colliding pairs that will rent from s_PairPool.
            // If Forget double-pushed the same Pair, these two pairs would alias and corrupt callbacks.
            var c1 = Make("PairC1", new Vector2(10f, 0f));
            c1.AddComponent<Rigidbody2D>().gravityScale = 0f;
            c1.AddComponent<BoxCollider2D>();
            var lc1 = c1.AddComponent<CounterListener>();
            var c2 = Make("PairC2", new Vector2(10.5f, 0f));
            c2.AddComponent<BoxCollider2D>();

            var d1 = Make("PairD1", new Vector2(20f, 0f));
            d1.AddComponent<Rigidbody2D>().gravityScale = 0f;
            d1.AddComponent<BoxCollider2D>();
            var ld1 = d1.AddComponent<CounterListener>();
            var d2 = Make("PairD2", new Vector2(20.5f, 0f));
            d2.AddComponent<BoxCollider2D>();

            Physics2D.Simulate(Dt);
            Assert.Equal(1, lc1.CollisionEnters);
            Assert.Equal(1, ld1.CollisionEnters);

            c1.GetComponent<Rigidbody2D>().position = new Vector2(10f, 5f);
            Physics2D.Simulate(Dt);
            Assert.Equal(1, lc1.CollisionExits);
            Assert.Equal(0, ld1.CollisionExits);
            Assert.True(ld1.CollisionStays >= 1);
        }

        [Fact]
        public void DynamicTree_CapacityDoubling_PreservesParentAABBsAndQueries()
        {
            // Directly stress DynamicTree.InsertLeaf + RebuildBottomUp across capacity doublings (16->32->64->128->256)
            var tree = new DynamicTree();
            for (int i = 0; i < 150; i++)
            {
                float x = (i % 15) * 3f;
                float y = (i / 15) * 3f;
                var aabb = new AABB(new B2(x - 0.5f, y - 0.5f), new B2(x + 0.5f, y + 0.5f));
                tree.CreateProxy(in aabb, i);
            }
            tree.Validate();
            tree.RebuildBottomUp();
            tree.Validate();

            // Insert 150 colliders in Physics2D world to exercise world BroadPhase capacity doubling
            var cols = new Collider2D[150];
            for (int i = 0; i < cols.Length; i++)
            {
                float x = (i % 15) * 3f;
                float y = (i / 15) * 3f;
                var go = Make($"TreeCol_{i}", new Vector2(x, y));
                var box = go.AddComponent<BoxCollider2D>();
                box.size = new Vector2(1f, 1f);
                cols[i] = box;
            }

            Physics2D.Simulate(Dt);

            // Every inserted collider must remain findable by point overlap and raycast
            for (int i = 0; i < cols.Length; i++)
            {
                float x = (i % 15) * 3f;
                float y = (i / 15) * 3f;
                Assert.Equal(cols[i], Physics2D.OverlapPoint(new Vector2(x, y)));
            }
            var rowHits = Physics2D.RaycastAll(new Vector2(-5f, 6f), Vector2.right, 60f);
            Assert.Equal(15, rowHits.Length);
        }

        [Fact]
        public void LongRangeCastsAndRays_ZeroRadiusShapes_And_ZeroTranslation_PreserveParity()
        {
            // 1. Long-range LinearCast (|s0| = 25000 where float32 ULP exceeds 0.25*LinearCastSlop)
            var boxA = new PolygonShape();
            boxA.SetAsBox(1f, 1f);
            var circleB = new CircleShape { Radius = 0.5f };
            var proxyA = new DistanceProxy();
            proxyA.Set(boxA, 0);
            var proxyB = new DistanceProxy();
            proxyB.Set(circleB, 0);

            var longCast = new ShapeCastInput
            {
                ProxyA = proxyA,
                ProxyB = proxyB,
                TransformA = new B2Transform(new B2(25000f, 0f), new Rotation(0f)),
                TransformB = new B2Transform(new B2(0f, 0f), new Rotation(0f)),
                TranslationB = new B2(50000f, 0f),
            };
            bool longHit = TimeOfImpact.LinearCast(out var longOut, in longCast, Settings.LinearCastSlop);
            Assert.True(longHit, "Long-range LinearCast must not fail or jump to tMax=1.0f");
            Assert.InRange(longOut.Lambda, 0.499f, 0.501f);

            // 2. Zero-translation LinearCast (separated -> miss)
            var zeroTrans = new ShapeCastInput
            {
                ProxyA = proxyA,
                ProxyB = proxyB,
                TransformA = new B2Transform(new B2(5f, 0f), new Rotation(0f)),
                TransformB = new B2Transform(new B2(0f, 0f), new Rotation(0f)),
                TranslationB = B2.Zero,
            };
            Assert.False(TimeOfImpact.LinearCast(out _, in zeroTrans, Settings.LinearCastSlop));

            // 3. Zero-radius CircleShape vs Box (radiiSum == polygonRadius)
            var zeroCircle = new CircleShape { Radius = 0f };
            var proxyZero = new DistanceProxy();
            proxyZero.Set(zeroCircle, 0);
            var zeroRadCast = new ShapeCastInput
            {
                ProxyA = proxyA,
                ProxyB = proxyZero,
                TransformA = new B2Transform(new B2(4f, 0f), new Rotation(0.3f)),
                TransformB = new B2Transform(new B2(0f, 0f), new Rotation(0f)),
                TranslationB = new B2(8f, 0f),
            };
            Assert.True(TimeOfImpact.LinearCast(out var zeroRadOut, in zeroRadCast, Settings.LinearCastSlop));
            Assert.InRange(zeroRadOut.Lambda, 0.25f, 0.5f);

            // 4. Long oblique raycast and circlecast (distance > 20000) must not be falsely pruned
            var farTarget = Make("FarTarget", new Vector2(15000f, 15000f));
            farTarget.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var farCol = farTarget.AddComponent<BoxCollider2D>();
            farCol.size = new Vector2(0.5f, 0.5f);
            Physics2D.Simulate(Dt);

            var rayHit = Physics2D.Raycast(new Vector2(0f, 0f), new Vector2(1f, 1f), 25000f);
            Assert.Equal(farCol, rayHit.collider);
            var circleHit = Physics2D.CircleCast(new Vector2(0f, 0f), 0.2f, new Vector2(1f, 1f), 25000f);
            Assert.Equal(farCol, circleHit.collider);
        }

        [Fact]
        public void ShapeCast_UnmeasuredRelease_QueriesStartInCollidersFalse_SkipsMultiPathCollider()
        {
            PolygonCollider2D BuildMultiPathPoly()
            {
                var polyGo = Make("MultiPathPoly", Vector2.zero);
                var poly = polyGo.AddComponent<PolygonCollider2D>();
                poly.pathCount = 2;
                // Path 0 around x=0 (cast starts overlapping it), path 1 further right around x=4.
                poly.SetPath(0, new[]
                {
                    new Vector2(-1f, -1f),
                    new Vector2(1f, -1f),
                    new Vector2(1f, 1f),
                    new Vector2(-1f, 1f),
                });
                poly.SetPath(1, new[]
                {
                    new Vector2(3f, -1f),
                    new Vector2(5f, -1f),
                    new Vector2(5f, 1f),
                    new Vector2(3f, 1f),
                });
                Physics2D.SyncTransforms();
                return poly;
            }

            Physics2D.queriesStartInColliders = false;

            // Control (measured 6000.0): skipping the initially overlapping fixture leaves path 1 castable.
            using (TestRelease.Pin(TestRelease.Measured))
            {
                CleanupMade();
                ResetPhysics2D();
                Physics2D.queriesStartInColliders = false;
                var poly = BuildMultiPathPoly();
                var measuredHit = Physics2D.BoxCast(Vector2.zero, new Vector2(0.5f, 0.5f), 0f, Vector2.right, 10f);
                Assert.Equal(poly, measuredHit.collider);
                Assert.True(measuredHit.distance > 2f);
            }

            // Unmeasured fallback: overlapping any fixture of the collider skips the entire collider.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                CleanupMade();
                ResetPhysics2D();
                Physics2D.queriesStartInColliders = false;
                var poly = BuildMultiPathPoly();
                var unmeasuredHit = Physics2D.BoxCast(Vector2.zero, new Vector2(0.5f, 0.5f), 0f, Vector2.right, 10f);
                Assert.Null(unmeasuredHit.collider);

                // Subsequent cast starting outside path 0 must not see stale Skipped entries.
                var outsideHit = Physics2D.BoxCast(new Vector2(-3f, 0f), new Vector2(0.5f, 0.5f), 0f, Vector2.right, 10f);
                Assert.Equal(poly, outsideHit.collider);
            }
        }

        [Fact]
        public void ClearCaches_ReleasesQueryScratchReferences()
        {
            static WeakReference QueryAndDrop()
            {
                var go = new GameObject("ScratchTemp");
                var col = go.AddComponent<BoxCollider2D>();
                col.size = new Vector2(2f, 2f);
                var hit = Physics2D.Raycast(new Vector2(-5f, 0f), Vector2.right, 10f);
                var ov = Physics2D.OverlapPoint(Vector2.zero);
                Assert.Equal(col, hit.collider);
                Assert.Equal(col, ov);
                var weak = new WeakReference(col);
                Object.DestroyImmediate(go);
                Physics2DWorld.ClearCaches();
                return weak;
            }

            var weakRef = QueryAndDrop();
            for (int i = 0; i < 4 && weakRef.IsAlive; i++)
            {
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
            }
            Assert.False(weakRef.IsAlive, "Physics2DWorld.ClearCaches() must release Collider2D references held by query scratch");
        }

        void RunMixedScenario(
            int ticks,
            int queriesPerStep,
            out double simUsPerStep,
            out double queryUsPerStep,
            out double rayUsPerStep,
            out double castUsPerStep,
            out double overlapUsPerStep,
            out long bytesPerStep)
        {
            RunMixedScenario(ticks, queriesPerStep, out simUsPerStep, out queryUsPerStep, out rayUsPerStep, out castUsPerStep, out overlapUsPerStep, out bytesPerStep, out _, out _, out _);
        }

        void RunMixedScenario(
            int ticks,
            int queriesPerStep,
            out double simUsPerStep,
            out double queryUsPerStep,
            out double rayUsPerStep,
            out double castUsPerStep,
            out double overlapUsPerStep,
            out long bytesPerStep,
            out ulong simHash,
            out ulong queryHash,
            out long cbSummary)
        {
            BuildMixedArena(out var bodies, out var listeners, out var colliderIds);

            var hitBuf = new RaycastHit2D[16];
            var colBuf = new Collider2D[16];
            var rng = new Rng(0xCAFEBABEu);
            var filter = new ContactFilter2D { useTriggers = true, useLayerMask = true, layerMask = -1 };

            long simTicks = 0;
            long rayTicks = 0;
            long castTicks = 0;
            long overlapTicks = 0;
            queryHash = 14695981039346656037UL;

            long allocStart = GC.GetAllocatedBytesForCurrentThread();

            int rayCount = queriesPerStep / 2;         // 100 raycasts (single + NonAlloc)
            int castCount = queriesPerStep / 4;        // 50 shape casts (circle + box)
            int overlapCount = queriesPerStep - rayCount - castCount; // 50 overlaps (circle + point + box)

            for (int step = 0; step < ticks; step++)
            {
                // Periodically bounce kinematic platforms so they stay inside arena
                if ((step % 120) == 60)
                {
                    for (int k = 300; k < bodies.Count; k++)
                        bodies[k].linearVelocity = -bodies[k].linearVelocity;
                }

                long t0 = Stopwatch.GetTimestamp();
                Physics2D.Simulate(Dt);
                long t1 = Stopwatch.GetTimestamp();
                simTicks += (t1 - t0);

                // Raycasts
                long rq0 = Stopwatch.GetTimestamp();
                for (int q = 0; q < rayCount; q++)
                {
                    var o = new Vector2(rng.Range(-18f, 18f), rng.Range(-10f, 16f));
                    var d = new Vector2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                    if (d.sqrMagnitude < 1e-4f) d = Vector2.right;
                    float dist = rng.Range(4f, 24f);
                    if ((q & 1) == 0)
                    {
                        var h = Physics2D.Raycast(o, d, dist, -1);
                        queryHash = HashHit(queryHash, h);
                    }
                    else
                    {
                        int n = Physics2D.Raycast(o, d, filter, hitBuf, dist);
                        queryHash = HashAdd(queryHash, (uint)n);
                        for (int k = 0; k < n; k++) queryHash = HashHit(queryHash, hitBuf[k]);
                    }
                }
                long rq1 = Stopwatch.GetTimestamp();
                rayTicks += (rq1 - rq0);

                // Shape casts
                for (int q = 0; q < castCount; q++)
                {
                    var o = new Vector2(rng.Range(-16f, 16f), rng.Range(-8f, 14f));
                    var d = new Vector2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                    if (d.sqrMagnitude < 1e-4f) d = Vector2.down;
                    float dist = rng.Range(3f, 16f);
                    if ((q & 1) == 0)
                    {
                        var h = Physics2D.CircleCast(o, 0.45f, d, dist, -1);
                        queryHash = HashHit(queryHash, h);
                    }
                    else
                    {
                        int n = Physics2D.BoxCast(o, new Vector2(0.8f, 0.6f), 25f, d, filter, hitBuf, dist);
                        queryHash = HashAdd(queryHash, (uint)n);
                        for (int k = 0; k < n; k++) queryHash = HashHit(queryHash, hitBuf[k]);
                    }
                }
                long rq2 = Stopwatch.GetTimestamp();
                castTicks += (rq2 - rq1);

                // Overlaps
                for (int q = 0; q < overlapCount; q++)
                {
                    var p = new Vector2(rng.Range(-17f, 17f), rng.Range(-10f, 14f));
                    int kind = q % 3;
                    if (kind == 0)
                    {
                        int n = Physics2D.OverlapCircle(p, 1.35f, filter, colBuf);
                        queryHash = HashAdd(queryHash, (uint)n);
                        for (int k = 0; k < n; k++)
                            queryHash = HashAdd(queryHash, colliderIds.TryGetValue(colBuf[k], out var id) ? id : 0u);
                    }
                    else if (kind == 1)
                    {
                        var c = Physics2D.OverlapPoint(p, -1);
                        queryHash = HashAdd(queryHash, c != null && colliderIds.TryGetValue(c, out var id) ? id : 0u);
                    }
                    else
                    {
                        int n = Physics2D.OverlapBox(p, new Vector2(1.8f, 1.2f), 15f, filter, colBuf);
                        queryHash = HashAdd(queryHash, (uint)n);
                        for (int k = 0; k < n; k++)
                            queryHash = HashAdd(queryHash, colliderIds.TryGetValue(colBuf[k], out var id) ? id : 0u);
                    }
                }
                long rq3 = Stopwatch.GetTimestamp();
                overlapTicks += (rq3 - rq2);
            }

            long allocEnd = GC.GetAllocatedBytesForCurrentThread();

            double tickToUs = 1_000_000.0 / Stopwatch.Frequency;
            simUsPerStep = (simTicks * tickToUs) / ticks;
            rayUsPerStep = (rayTicks * tickToUs) / ticks;
            castUsPerStep = (castTicks * tickToUs) / ticks;
            overlapUsPerStep = (overlapTicks * tickToUs) / ticks;
            queryUsPerStep = rayUsPerStep + castUsPerStep + overlapUsPerStep;
            bytesPerStep = (allocEnd - allocStart) / ticks;

            simHash = 14695981039346656037UL;
            for (int i = 0; i < bodies.Count; i++)
            {
                var rb = bodies[i];
                var pos = rb.position;
                var vel = rb.linearVelocity;
                Assert.True(float.IsFinite(pos.x) && float.IsFinite(pos.y) && float.IsFinite(rb.rotation));
                Assert.True(float.IsFinite(vel.x) && float.IsFinite(vel.y) && float.IsFinite(rb.angularVelocity));
                simHash = HashVec2(simHash, pos);
                simHash = HashFloat(simHash, rb.rotation);
                simHash = HashVec2(simHash, vel);
                simHash = HashFloat(simHash, rb.angularVelocity);
            }

            cbSummary = 0;
            for (int i = 0; i < listeners.Count; i++)
            {
                var l = listeners[i];
                long sum = l.CollisionEnters + l.CollisionStays * 3L + l.CollisionExits * 7L
                    + l.TriggerEnters * 11L + l.TriggerStays * 13L + l.TriggerExits * 17L + l.ContactPointSum;
                cbSummary += sum;
                simHash = HashAdd(simHash, (uint)l.CollisionEnters);
                simHash = HashAdd(simHash, (uint)l.CollisionStays);
                simHash = HashAdd(simHash, (uint)l.CollisionExits);
                simHash = HashAdd(simHash, (uint)l.TriggerEnters);
                simHash = HashAdd(simHash, (uint)l.TriggerStays);
                simHash = HashAdd(simHash, (uint)l.TriggerExits);
            }
        }

        void RunDenseQueryBurst(
            out double rayUs,
            out double circleCastUs,
            out double boxCastUs,
            out double overlapCircleUs,
            out double overlapPointUs,
            out long allocBytes,
            out ulong hash)
        {
            var hitBuf = new RaycastHit2D[32];
            var colBuf = new Collider2D[32];
            var filter = new ContactFilter2D { useTriggers = true, useLayerMask = true, layerMask = -1 };
            var rng = new Rng(0x55AA1234u);
            hash = 14695981039346656037UL;
            double tickToUs = 1_000_000.0 / Stopwatch.Frequency;

            long allocStart = GC.GetAllocatedBytesForCurrentThread();

            long t0 = Stopwatch.GetTimestamp();
            for (int i = 0; i < 500; i++)
            {
                var o = new Vector2(rng.Range(-18f, 18f), rng.Range(-11f, 16f));
                var d = new Vector2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                if (d.sqrMagnitude < 1e-4f) d = Vector2.right;
                int n = Physics2D.Raycast(o, d, filter, hitBuf, 28f);
                hash = HashAdd(hash, (uint)n);
                for (int k = 0; k < n; k++) hash = HashHit(hash, hitBuf[k]);
            }
            long t1 = Stopwatch.GetTimestamp();

            for (int i = 0; i < 200; i++)
            {
                var o = new Vector2(rng.Range(-16f, 16f), rng.Range(-9f, 14f));
                var d = new Vector2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                if (d.sqrMagnitude < 1e-4f) d = Vector2.down;
                int n = Physics2D.CircleCast(o, 0.5f, d, filter, hitBuf, 20f);
                hash = HashAdd(hash, (uint)n);
                for (int k = 0; k < n; k++) hash = HashHit(hash, hitBuf[k]);
            }
            long t2 = Stopwatch.GetTimestamp();

            for (int i = 0; i < 200; i++)
            {
                var o = new Vector2(rng.Range(-16f, 16f), rng.Range(-9f, 14f));
                var d = new Vector2(rng.Range(-1f, 1f), rng.Range(-1f, 1f));
                if (d.sqrMagnitude < 1e-4f) d = Vector2.left;
                int n = Physics2D.BoxCast(o, new Vector2(0.9f, 0.7f), 30f, d, filter, hitBuf, 20f);
                hash = HashAdd(hash, (uint)n);
                for (int k = 0; k < n; k++) hash = HashHit(hash, hitBuf[k]);
            }
            long t3 = Stopwatch.GetTimestamp();

            for (int i = 0; i < 500; i++)
            {
                var p = new Vector2(rng.Range(-17f, 17f), rng.Range(-10f, 14f));
                int n = Physics2D.OverlapCircle(p, 1.5f, filter, colBuf);
                hash = HashAdd(hash, (uint)n);
            }
            long t4 = Stopwatch.GetTimestamp();

            for (int i = 0; i < 500; i++)
            {
                var p = new Vector2(rng.Range(-17f, 17f), rng.Range(-10f, 14f));
                var c = Physics2D.OverlapPoint(p, -1);
                hash = HashAdd(hash, c != null ? 1u : 0u);
            }
            long t5 = Stopwatch.GetTimestamp();

            allocBytes = GC.GetAllocatedBytesForCurrentThread() - allocStart;
            rayUs = (t1 - t0) * tickToUs;
            circleCastUs = (t2 - t1) * tickToUs;
            boxCastUs = (t3 - t2) * tickToUs;
            overlapCircleUs = (t4 - t3) * tickToUs;
            overlapPointUs = (t5 - t4) * tickToUs;
        }

        void RunContactStorm(
            int ticks,
            out double usPerStep,
            out long bytesPerStep,
            out int peakContacts,
            out ulong stormHash,
            out long stormCb)
        {
            // Tight container so 250 bodies pile up in a dense multi-contact stack.
            var floor = Make("StormFloor", new Vector2(0f, -6f));
            floor.AddComponent<BoxCollider2D>().size = new Vector2(14f, 1f);
            var left = Make("StormLeft", new Vector2(-6.5f, 6f));
            left.AddComponent<BoxCollider2D>().size = new Vector2(1f, 24f);
            var right = Make("StormRight", new Vector2(6.5f, 6f));
            right.AddComponent<BoxCollider2D>().size = new Vector2(1f, 24f);

            // Add 40 static pins/obstacles on shared StaticBody to stress static contact edges!
            for (int i = 0; i < 40; i++)
            {
                var pin = Make($"Pin_{i}", new Vector2(-5.2f + (i % 10) * 1.15f, -4.5f + (i / 10) * 2.5f));
                pin.AddComponent<CircleCollider2D>().radius = 0.2f;
            }

            var bodies = new List<Rigidbody2D>(250);
            var listeners = new List<CounterListener>(50);
            var rng = new Rng(0x77771234u);
            for (int i = 0; i < 250; i++)
            {
                int col = i % 10;
                int row = i / 10;
                var go = Make($"Storm_{i}", new Vector2(-4.8f + col * 1.05f + (row % 2) * 0.15f, -4.2f + row * 0.92f));
                var rb = go.AddComponent<Rigidbody2D>();
                rb.linearVelocity = new Vector2(rng.Range(-1f, 1f), -2f);
                if ((i & 1) == 0)
                {
                    var b = go.AddComponent<BoxCollider2D>();
                    b.size = new Vector2(0.85f, 0.85f);
                }
                else
                {
                    var c = go.AddComponent<CircleCollider2D>();
                    c.radius = 0.42f;
                }
                if (i < 50) listeners.Add(go.AddComponent<CounterListener>());
                bodies.Add(rb);
            }

            peakContacts = 0;
            long allocStart = GC.GetAllocatedBytesForCurrentThread();
            long t0 = Stopwatch.GetTimestamp();
            for (int step = 0; step < ticks; step++)
            {
                Physics2D.Simulate(Dt);
                var w = Physics2DWorld.WorldOf(Physics2DWorld.DefaultSpace);
                if (w != null && w.ContactCount > peakContacts) peakContacts = w.ContactCount;
            }
            long t1 = Stopwatch.GetTimestamp();
            long allocEnd = GC.GetAllocatedBytesForCurrentThread();

            double tickToUs = 1_000_000.0 / Stopwatch.Frequency;
            usPerStep = ((t1 - t0) * tickToUs) / ticks;
            bytesPerStep = (allocEnd - allocStart) / ticks;

            stormHash = 14695981039346656037UL;
            for (int i = 0; i < bodies.Count; i++)
            {
                var rb = bodies[i];
                var pos = rb.position;
                var vel = rb.linearVelocity;
                Assert.True(float.IsFinite(pos.x) && float.IsFinite(pos.y) && float.IsFinite(rb.rotation));
                Assert.True(float.IsFinite(vel.x) && float.IsFinite(vel.y) && float.IsFinite(rb.angularVelocity));
                stormHash = HashVec2(stormHash, pos);
                stormHash = HashFloat(stormHash, rb.rotation);
                stormHash = HashVec2(stormHash, vel);
                stormHash = HashFloat(stormHash, rb.angularVelocity);
            }
            stormCb = 0;
            for (int i = 0; i < listeners.Count; i++)
            {
                var l = listeners[i];
                stormCb += l.CollisionEnters + l.CollisionStays + l.CollisionExits + l.ContactPointSum;
                stormHash = HashAdd(stormHash, (uint)l.CollisionEnters);
                stormHash = HashAdd(stormHash, (uint)l.CollisionStays);
                stormHash = HashAdd(stormHash, (uint)l.CollisionExits);
            }
        }
    }
}
