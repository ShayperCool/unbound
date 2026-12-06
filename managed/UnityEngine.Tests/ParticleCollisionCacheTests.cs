using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>World collisions at Medium and Low quality and planes in a scaled simulation space.
    /// The 6000.0 Manual: Medium and Low "use a grid of voxels to cache previous collisions",
    /// Medium "makes more queries per frame than Low", both are "only suitable for static
    /// colliders". The rules asserted (which frames query, a paused system never querying, the
    /// plane carried through its point nearest the world origin) are those Unity 6000.0.71f1
    /// shows in tests/projects/particlerender collide/world/slope_*, collide/cache/*,
    /// collide/planes/scaled_y.</summary>
    [Collection("Particle culling frames")]
    public sealed class ParticleCollisionCacheTests : IDisposable
    {
        const float Dt = 0.02f;
        readonly float m_DeltaTime = Time.s_DeltaTime;
        readonly float m_UnscaledDeltaTime = Time.s_UnscaledDeltaTime;
        readonly int m_FrameCount = Time.s_FrameCount;
        readonly int m_Budget = QualitySettings.particleRaycastBudget;
        readonly string m_Version = ProjectInfo.UnityVersion;
        readonly List<Object> m_Objects = new List<Object>();

        public ParticleCollisionCacheTests()
        {
            ProjectInfo.UnityVersion = "6000.0.71f1";
            Time.s_DeltaTime = Dt;
            Time.s_UnscaledDeltaTime = Dt;
            QualitySettings.particleRaycastBudget = 4096;
        }

        public void Dispose()
        {
            foreach (var o in m_Objects) if (o != null) Object.DestroyImmediate(o);
            ParticleSystemManager.EndUpdateAll();
            ProjectInfo.UnityVersion = m_Version;
            Time.s_DeltaTime = m_DeltaTime;
            Time.s_UnscaledDeltaTime = m_UnscaledDeltaTime;
            Time.s_FrameCount = m_FrameCount;
            QualitySettings.particleRaycastBudget = m_Budget;
        }

        static void Frame()
        {
            ParticleSystemManager.UpdateAll();
            ParticleSystemManager.CompleteUpdate();
            ParticleSystemManager.EndUpdateAll();
            Time.s_FrameCount++;
        }

        /// <summary>A box whose top is at y 0 and a system <paramref name="height"/> above it
        /// dropping one particle (radius 0.1) at <paramref name="speed"/> (by default 0.5 above at
        /// 5 units/s, reaching the box in its fourth frame).</summary>
        ParticleSystem Dropping(ParticleSystemCollisionQuality quality, float height = 0.5f, float speed = 5f, short count = 1, bool twoD = false)
        {
            var boxObject = new GameObject("box");
            boxObject.transform.position = new Vector3(0f, -1f, 0f);
            if (twoD) boxObject.AddComponent<BoxCollider2D>().size = new Vector2(4f, 2f);
            else boxObject.AddComponent<BoxCollider>().size = new Vector3(4f, 2f, 4f);
            m_Objects.Add(boxObject);
            Physics.SyncTransforms();
            var go = new GameObject("particles");
            m_Objects.Add(go);
            go.SetActive(false);
            go.transform.SetPositionAndRotation(new Vector3(0f, height, 0f), Quaternion.Euler(90f, 0f, 0f));
            var ps = go.AddComponent<ParticleSystem>();
            ps.useAutoRandomSeed = false;
            var main = ps.main; main.playOnAwake = false; main.loop = false; main.startLifetime = 5f; main.startSpeed = speed; main.startSize = 0.2f;
            main.simulationSpace = ParticleSystemSimulationSpace.World; main.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
            var shape = ps.shape; shape.enabled = false;
            var emission = ps.emission; emission.rateOverTime = 0f; emission.SetBursts(new[] { new ParticleSystem.Burst(0f, count) });
            var c = ps.collision; c.enabled = true; c.type = ParticleSystemCollisionType.World;
            c.mode = twoD ? ParticleSystemCollisionMode.Collision2D : ParticleSystemCollisionMode.Collision3D;
            c.quality = quality; c.bounce = 1f; c.dampen = 0f; c.lifetimeLoss = 0f;
            go.SetActive(true);
            return ps;
        }

        static ParticleSystem.Particle Only(ParticleSystem ps)
        {
            var particles = new ParticleSystem.Particle[2];
            Assert.Equal(1, ps.GetParticles(particles));
            return particles[0];
        }

        [Theory]
        [InlineData(ParticleSystemCollisionQuality.High, false)]
        [InlineData(ParticleSystemCollisionQuality.Medium, false)]
        [InlineData(ParticleSystemCollisionQuality.High, true)]
        [InlineData(ParticleSystemCollisionQuality.Medium, true)]
        public void HighAndMediumWithTheDefaultBudgetBounceInTheSameFrame(ParticleSystemCollisionQuality quality, bool twoD)
        {
            var ps = Dropping(quality, twoD: twoD);
            ps.Play();
            for (int frame = 0; frame < 6; frame++) Frame();
            Assert.True(Only(ps).velocity.y > 0f, quality + " did not bounce");
        }

        [Fact]
        public void ALowSystemQueriesOnlyEveryFifthFrame()
        {
            // Its first query comes in its fifth frame: the particle meets the box in its fourth,
            // with no plane cached, and goes through.
            var ps = Dropping(ParticleSystemCollisionQuality.Low);
            ps.Play();
            for (int frame = 0; frame < 6; frame++) Frame();
            Assert.True(Only(ps).velocity.y < 0f);
        }

        [Theory]
        [InlineData(ParticleSystemCollisionQuality.Medium, false)]
        [InlineData(ParticleSystemCollisionQuality.Low, true)]
        public void OnlyALowSystemMeetsThePlaneOfAColliderThatLeft(ParticleSystemCollisionQuality quality, bool bounces)
        {
            // The cache is meant for static colliders (6000.0 Manual). Two particles in one voxel
            // start 1.5 above the box at 3.2 units/s; Low's first query (its fifth frame) finds the
            // box, which then goes far away. Low meets the cached plane in its 22nd frame (between
            // queries); Medium queries every frame and goes through (tests/projects/particlerender
            // collide/cache/gone_*).
            var ps = Dropping(quality, height: 1.5f, speed: 3.2f, count: 2);
            var box = m_Objects[0] as GameObject;
            ps.Play();
            for (int frame = 0; frame < 5; frame++) Frame();
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            var particles = new ParticleSystem.Particle[2];
            bool bounced = false;
            for (int frame = 5; frame < 40 && !bounced; frame++)
            {
                Frame();
                Assert.Equal(2, ps.GetParticles(particles));
                bounced = particles[0].velocity.y > 0f && particles[1].velocity.y > 0f;
            }
            Assert.Equal(bounces, bounced);
        }

        [Theory]
        [InlineData(ParticleSystemCollisionQuality.High, true, false, true)]
        [InlineData(ParticleSystemCollisionQuality.Medium, true, false, false)]
        [InlineData(ParticleSystemCollisionQuality.Medium, true, true, true)]
        [InlineData(ParticleSystemCollisionQuality.High, false, false, true)]
        [InlineData(ParticleSystemCollisionQuality.Medium, false, false, false)]
        [InlineData(ParticleSystemCollisionQuality.Medium, false, true, false)]
        public void OnlyHighQualityMeetsABody(ParticleSystemCollisionQuality quality, bool twoD, bool kinematic, bool bounces)
        {
            // Medium and Low are the "Static Colliders" qualities (6000.0 Manual): they pass a 2D
            // Dynamic body and a 3D collider of any Rigidbody (particlerender collide/rules/*,
            // collide/world2d/force_speed_medium).
            var ps = Dropping(quality, twoD: twoD);
            var box = m_Objects[0] as GameObject;
            if (twoD)
            {
                var body = box.AddComponent<Rigidbody2D>();
                body.gravityScale = 0f;
                if (kinematic) body.bodyType = RigidbodyType2D.Kinematic;
            }
            else
            {
                var body = box.AddComponent<Rigidbody>();
                body.useGravity = false;
                body.isKinematic = kinematic;
            }
            ps.Play();
            for (int frame = 0; frame < 6; frame++) Frame();
            Assert.Equal(bounces, Only(ps).velocity.y > 0f);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void ACachedPlaneOfADestroyedColliderStillBouncesWithoutAnEvent(bool twoD)
        {
            // As OnlyALowSystemMeetsThePlaneOfAColliderThatLeft, the collider destroyed instead of
            // moved: the cached plane still bounces the particles; the event has nobody to go to.
            var ps = Dropping(ParticleSystemCollisionQuality.Low, height: 1.5f, speed: 3.2f, count: 2, twoD: twoD);
            var c = ps.collision; c.sendCollisionMessages = true;
            var box = m_Objects[0] as GameObject;
            ps.Play();
            for (int frame = 0; frame < 5; frame++) Frame();
            Object.DestroyImmediate(box);
            var particles = new ParticleSystem.Particle[2];
            bool bounced = false;
            for (int frame = 5; frame < 40 && !bounced; frame++)
            {
                Frame();
                Assert.Equal(2, ps.GetParticles(particles));
                bounced = particles[0].velocity.y > 0f && particles[1].velocity.y > 0f;
            }
            Assert.True(bounced);
            Assert.Empty(ps.m_CollisionEvents);
        }

        [Theory]
        [InlineData(0)]
        [InlineData(100)]
        public void APrewarmMakesNoQueriesWhateverRaysEarlierFramesLeft(int leftover)
        {
            // A looping Low system prewarms over a box with nothing cached: like a system advanced
            // by Simulate, it makes no queries, so no prewarmed particle has bounced, whatever
            // queries the system had left from earlier frames.
            var ps = Dropping(ParticleSystemCollisionQuality.Low);
            var main = ps.main; main.loop = true; main.prewarm = true; main.duration = 1f;
            var emission = ps.emission; emission.rateOverTime = 10f;
            typeof(ParticleSystem).GetField("m_Rays", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
                .SetValue(ps, leftover);
            ps.Play();
            var particles = new ParticleSystem.Particle[ps.particleCount];
            Assert.True(ps.GetParticles(particles) > 10);
            Assert.All(particles, p => Assert.True(p.velocity.y <= 0f, $"bounced at y {p.position.y}"));
        }

        [Fact]
        public void APausedSystemNeverQueries()
        {
            // Advanced by Simulate only, a Medium system gets no queries and meets no plane.
            var ps = Dropping(ParticleSystemCollisionQuality.Medium);
            ps.Simulate(0f, true, true, false);
            for (int frame = 0; frame < 6; frame++)
            {
                ps.Simulate(Dt, true, false, false);
                Frame();
            }
            Assert.True(Only(ps).velocity.y < 0f);
        }

        [Fact]
        public void APlaneIsCarriedIntoAScaledSpaceThroughItsPointNearestTheWorldOrigin()
        {
            // A Local system scaled (1, 2.5, 1), turned 90 degrees about x, far from the origin; a
            // plane turned 20 degrees about x near it. In simulation space the plane's up carried
            // in like a direction is the normal; the plane goes through its point nearest the world
            // origin, carried in like a point. A particle placed half a radius in front of that
            // plane bounces; by the plane through the transform's position it would be far from it.
            var plane = new GameObject("plane").transform;
            m_Objects.Add(plane.gameObject);
            plane.SetPositionAndRotation(new Vector3(96f, -0.5f, 60f), Quaternion.Euler(20f, 0f, 0f));
            var go = new GameObject("particles");
            m_Objects.Add(go);
            go.SetActive(false);
            go.transform.SetPositionAndRotation(new Vector3(96f, 1f, 60f), Quaternion.Euler(90f, 0f, 0f));
            go.transform.localScale = new Vector3(1f, 2.5f, 1f);
            var ps = go.AddComponent<ParticleSystem>();
            var main = ps.main; main.playOnAwake = false; main.startSpeed = 0f; main.startSize = 0.2f; main.startLifetime = 10f;
            var emission = ps.emission; emission.rateOverTime = 0f;
            var shape = ps.shape; shape.enabled = false;
            var c = ps.collision; c.enabled = true; c.type = ParticleSystemCollisionType.Planes; c.AddPlane(plane); c.bounce = 1f;
            go.SetActive(true);
            ps.Simulate(0f, false, true, false);

            var toSim = go.transform.localToWorldMatrix.inverse;
            var n = plane.up;
            var nearest = n * Vector3.Dot(n, plane.position);
            var normal = toSim.MultiplyVector(n).normalized;
            float offset = -Vector3.Dot(normal, toSim.MultiplyPoint3x4(nearest));
            float byPosition = -Vector3.Dot(normal, toSim.MultiplyPoint3x4(plane.position));
            Assert.True(Mathf.Abs(offset - byPosition) > 1f);
            // Moving into the plane at 1 unit/s, ending the step 0.05 in front of it.
            var velocity = -normal;
            var end = -normal * (offset - 0.05f);
            ps.SetParticles(new[] { new ParticleSystem.Particle
            {
                position = end - velocity * 0.025f, velocity = velocity, startLifetime = 10f, remainingLifetime = 10f, startSize = 0.2f,
            } });
            ps.Simulate(0.025f, false, false, false);
            var particles = new ParticleSystem.Particle[1];
            ps.GetParticles(particles);
            Assert.True(Vector3.Dot(particles[0].velocity, normal) > 0f, "no bounce");
        }

        [Fact]
        public void ACachedQueryPassesAColliderUnderAKinematicRigidbody()
        {
            const ParticleSystemCollisionQuality quality = ParticleSystemCollisionQuality.Medium;
            // tests/projects/particlecollision collide/Parent through the voxel cache: Medium is a
            // "Static Colliders" quality, so a collider under a Rigidbody, Kinematic too, is never
            // met and no event goes to either object (particlerender collide/rules/3d/medium_kinematic).
            QualitySettings.particleRaycastBudget = 1;
            var ps = Dropping(quality, count: 8);
            var box = Object.FindObjectsByType<BoxCollider>(FindObjectsSortMode.None).First(b => b.name == "box");
            var body = new GameObject("body");
            m_Objects.Add(body);
            body.AddComponent<Rigidbody>().isKinematic = true;
            box.transform.SetParent(body.transform, true);
            Physics.SyncTransforms();
            var c = ps.collision; c.sendCollisionMessages = true;
            ps.Play();
            int toBody = 0, toBox = 0;
            var events = new List<ParticleCollisionEvent>();
            for (int frame = 0; frame < 20; frame++)
            {
                Frame();
                toBody += ps.GetCollisionEvents(body, events);
                toBox += ps.GetCollisionEvents(box.gameObject, events);
            }
            Assert.Equal(0, toBody);
            Assert.Equal(0, toBox);
            // The particles went on through the box (its top at y 0).
            var particles = new ParticleSystem.Particle[8];
            Assert.Equal(8, ps.GetParticles(particles));
            Assert.All(particles, p => Assert.True(p.velocity.y < 0f && p.position.y < -0.5f, $"at {p.position.y} moving {p.velocity.y}"));
        }

        [Fact]
        public void A2DCachedContactUnderAKinematicBodyReportsToTheBodysObject()
        {
            // Medium meets a Kinematic Rigidbody2D's collider (particlerender
            // collide/rules/2d/medium_kinematic); a cached contact reports to the body's object as a
            // queried one does (collide/world2d/kinematic).
            QualitySettings.particleRaycastBudget = 1;
            var ps = Dropping(ParticleSystemCollisionQuality.Medium, count: 8, twoD: true);
            var box = m_Objects[0] as GameObject;
            var body = new GameObject("body");
            m_Objects.Add(body);
            body.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Kinematic;
            box.transform.SetParent(body.transform, true);
            Physics2D.SyncTransforms();
            var c = ps.collision; c.sendCollisionMessages = true;
            ps.Play();
            int toBody = 0, toBox = 0;
            var events = new List<ParticleCollisionEvent>();
            for (int frame = 0; frame < 20; frame++)
            {
                Frame();
                toBody += ps.GetCollisionEvents(body, events);
                toBox += ps.GetCollisionEvents(box, events);
            }
            Assert.True(toBody > 1, $"{toBody} events reported to the body's object");
            Assert.Equal(0, toBox);
        }

        ParticleSystem SpreadDropping(ParticleSystemCollisionQuality quality, int count, float height = 1.5f, float speed = 3.2f, float voxelSize = 0.5f, bool useBurst = true)
        {
            var boxObject = new GameObject("wide_box");
            boxObject.transform.position = new Vector3(0f, -1f, 0f);
            boxObject.AddComponent<BoxCollider>().size = new Vector3(200f, 2f, 20f);
            m_Objects.Add(boxObject);
            Physics.SyncTransforms();

            var go = new GameObject("spread_particles");
            m_Objects.Add(go);
            go.SetActive(false);
            go.transform.SetPositionAndRotation(new Vector3(0f, height, 0f),
                useBurst ? Quaternion.Euler(180f, 0f, 0f) : Quaternion.Euler(90f, 0f, 0f));
            var ps = go.AddComponent<ParticleSystem>();
            ps.useAutoRandomSeed = false;
            ps.randomSeed = 12345u;
            var main = ps.main;
            main.playOnAwake = false;
            main.loop = false;
            main.startLifetime = 5f;
            main.startSpeed = speed;
            main.startSize = 0.2f;
            main.simulationSpace = ParticleSystemSimulationSpace.World;
            main.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
            var shape = ps.shape;
            shape.enabled = useBurst;
            if (useBurst)
            {
                shape.shapeType = ParticleSystemShapeType.SingleSidedEdge;
                shape.radius = 20f;
                shape.radiusMode = ParticleSystemShapeMultiModeValue.BurstSpread;
            }
            var emission = ps.emission;
            emission.rateOverTime = 0f;
            if (useBurst)
                emission.SetBursts(new[] { new ParticleSystem.Burst(0f, (short)count) });
            var c = ps.collision;
            c.enabled = true;
            c.type = ParticleSystemCollisionType.World;
            c.mode = ParticleSystemCollisionMode.Collision3D;
            c.quality = quality;
            c.voxelSize = voxelSize;
            c.bounce = 1f;
            c.dampen = 0f;
            c.lifetimeLoss = 0f;
            go.SetActive(true);
            if (!useBurst)
            {
                var seeded = new ParticleSystem.Particle[count];
                for (int i = 0; i < count; i++)
                {
                    seeded[i] = new ParticleSystem.Particle
                    {
                        position = new Vector3((i - count / 2) * 3f, height, 0f),
                        velocity = new Vector3(0f, -speed, 0f),
                        startLifetime = 5f,
                        remainingLifetime = 5f,
                        startSize = 0.2f,
                    };
                }
                ps.SetParticles(seeded, count);
            }
            return ps;
        }

        [Theory]
        [InlineData(0, 0)]
        [InlineData(1, 4)]
        [InlineData(2, 4)]
        [InlineData(4, 4)]
        [InlineData(5, 8)]
        [InlineData(8, 8)]
        [InlineData(9, 12)]
        public void RayBudgetRoundsUpToMultipleOfFour(int budget, int expectedBounced)
        {
            QualitySettings.particleRaycastBudget = budget;
            var ps = SpreadDropping(ParticleSystemCollisionQuality.Medium, count: 12, height: 0.45f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            var box = m_Objects[0] as GameObject;
            ps.Play();
            // Frame 0 queries slots [0..rounded) and caches their distinct voxels.
            Frame();
            // Zero the budget and remove the box so subsequent frames collide only with planes cached on frame 0.
            QualitySettings.particleRaycastBudget = 0;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 1; f < 10; f++) Frame();
            var particles = new ParticleSystem.Particle[12];
            Assert.Equal(12, ps.GetParticles(particles));
            int bounced = 0;
            for (int i = 0; i < 12; i++)
                if (particles[i].velocity.y > 0f) bounced++;
            Assert.Equal(expectedBounced, bounced);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void StoppedEmptyAndPausedSystemsDoNotTakeRayBudget(bool pausedExtra)
        {
            QualitySettings.particleRaycastBudget = 2;
            var lowA = SpreadDropping(ParticleSystemCollisionQuality.Low, count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            var lowB = SpreadDropping(ParticleSystemCollisionQuality.Low, count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            var extra = SpreadDropping(ParticleSystemCollisionQuality.Medium, count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: true);
            if (pausedExtra)
            {
                extra.Play();
                extra.Pause();
            }
            // If extra took a share on frame 4, share = 2 / 3 = 0, starving lowB.
            lowA.Play();
            lowB.Play();
            for (int f = 0; f < 5; f++) Frame();
            foreach (var obj in m_Objects)
                if (obj is GameObject go && go.name == "wide_box")
                    go.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 30; f++) Frame();
            var buf = new ParticleSystem.Particle[4];
            Assert.Equal(4, lowA.GetParticles(buf));
            Assert.All(buf, p => Assert.True(p.velocity.y > 0f));
            Assert.Equal(4, lowB.GetParticles(buf));
            Assert.All(buf, p => Assert.True(p.velocity.y > 0f));
        }

        [Theory]
        [InlineData(true, new[] { 4, 5 })]
        [InlineData(false, new[] { 0, 1, 2, 3, 4, 5 })]
        public void NewbornFourParticleChunksAdvanceRollingRayOffset(bool useBurst, int[] expectedSlots)
        {
            var ps = SpreadDropping(ParticleSystemCollisionQuality.Low, count: 6, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: useBurst);
            var box = m_Objects[0] as GameObject;
            ps.Play();
            for (int f = 0; f < 5; f++) Frame();
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 30; f++) Frame();
            var buf = new ParticleSystem.Particle[6];
            Assert.Equal(6, ps.GetParticles(buf));
            var bounced = new List<int>();
            for (int i = 0; i < 6; i++)
                if (buf[i].velocity.y > 0f) bounced.Add(i);
            Assert.Equal(expectedSlots, bounced);
        }

        [Theory]
        [InlineData(false, false)]
        [InlineData(true, true)]
        public void SimulateAfterPlayPassesZeroRayBudgetAndUsesOnlyCachedPlanes(bool warmCache, bool expectedBounce)
        {
            // Seed 1 particle before Play so frame 0 starts with m_Count == 1 and receives m_AssignedRays > 0.
            var ps = SpreadDropping(ParticleSystemCollisionQuality.Medium, count: 1, height: warmCache ? 0.8f : 1.5f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            var box = m_Objects[0] as GameObject;
            if (!warmCache)
            {
                box.transform.position = new Vector3(0f, -50f, 0f);
                Physics.SyncTransforms();
            }
            ps.Play();
            Frame();
            int assigned = (int)typeof(ParticleSystem).GetField("m_AssignedRays", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.GetValue(ps)!;
            Assert.True(assigned > 0, $"expected played frame with seeded particle to receive rays, got {assigned}");
            ps.Pause();
            box.transform.position = new Vector3(0f, warmCache ? -50f : -1f, 0f);
            Physics.SyncTransforms();
            for (int f = 0; f < 25; f++)
                ps.Simulate(Dt, true, false, false);
            Assert.Equal(expectedBounce, Only(ps).velocity.y > 0f);
        }

        [Fact]
        public void VoxelSizeClampsPreservesNaNAndKeepsCachedPlanesAcrossChanges()
        {
            var ps = Dropping(ParticleSystemCollisionQuality.Low, height: 0.45f, speed: 2.0f, count: 1);
            var c = ps.collision;
            c.voxelSize = -1f;
            Assert.Equal(1e-4f, c.voxelSize);
            c.voxelSize = 0f;
            Assert.Equal(1e-4f, c.voxelSize);
            c.voxelSize = float.NegativeInfinity;
            Assert.Equal(1e-4f, c.voxelSize);
            c.voxelSize = float.NaN;
            Assert.True(float.IsNaN(c.voxelSize));

            // Start near origin so voxel (0, 0, 0) stays the same across voxelSize 0.5 -> 1.0.
            // Frame 4 caches at y~0.25; frame 9 queries and misses (leaving cache intact); frame 11 crosses y=0 on a non-query frame.
            c.voxelSize = 0.5f;
            var box = m_Objects[0] as GameObject;
            ps.Play();
            for (int f = 0; f < 5; f++) Frame();
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            c.voxelSize = 1.0f;
            for (int f = 5; f < 16; f++) Frame();
            Assert.True(Only(ps).velocity.y > 0f);
        }

        sealed class CollisionCallbackCounter : MonoBehaviour
        {
            public int Count;
            void OnParticleCollision(GameObject other) => Count++;
        }

        [Theory]
        [InlineData("moved", true)]
        [InlineData("disabled", true)]
        [InlineData("deactivated", true)]
        [InlineData("destroyed", false)]
        public void StaleCachedColliderStillBouncesAndReportsEventsUnlessDestroyed(string action, bool expectsEvents)
        {
            var ps = Dropping(ParticleSystemCollisionQuality.Low, height: 1.5f, speed: 3.2f, count: 2);
            var c = ps.collision;
            c.sendCollisionMessages = true;
            var box = m_Objects[0] as GameObject;
            var boxCounter = box.AddComponent<CollisionCallbackCounter>();
            var psCounter = ps.gameObject.AddComponent<CollisionCallbackCounter>();
            ps.Play();
            for (int f = 0; f < 5; f++) Frame();
            switch (action)
            {
                case "moved":
                    box.transform.position = new Vector3(0f, -50f, 0f);
                    Physics.SyncTransforms();
                    break;
                case "disabled":
                    box.GetComponent<BoxCollider>().enabled = false;
                    Physics.SyncTransforms();
                    break;
                case "deactivated":
                    box.SetActive(false);
                    Physics.SyncTransforms();
                    break;
                case "destroyed":
                    Object.DestroyImmediate(box);
                    break;
            }
            var buf = new ParticleSystem.Particle[2];
            int totalEvents = 0;
            var events = new List<ParticleCollisionEvent>();
            bool bounced = false;
            for (int f = 5; f < 30; f++)
            {
                Frame();
                if (box != null) totalEvents += ps.GetCollisionEvents(box, events);
                Assert.Equal(2, ps.GetParticles(buf));
                if (buf[0].velocity.y > 0f && buf[1].velocity.y > 0f) bounced = true;
            }
            Assert.True(bounced);
            Assert.Equal(expectsEvents, totalEvents > 0);
            Assert.Equal(expectsEvents, psCounter.Count > 0);
            Assert.Equal(expectsEvents, boxCounter != null && boxCounter.Count > 0);
        }

        [Fact]
        public void MovedColliderInReachOverwritesCachedPlaneOnNextQueryFrame()
        {
            var ps = Dropping(ParticleSystemCollisionQuality.Low, height: 1.5f, speed: 3.2f, count: 2);
            var box = m_Objects[0] as GameObject;
            ps.Play();
            // Frame 4 caches plane at y = 0.
            for (int f = 0; f < 5; f++) Frame();
            // Move box down to top at y = -0.35 (still within 4-voxel sweep reach) before frame 9 query.
            box.transform.position = new Vector3(0f, -1.35f, 0f);
            Physics.SyncTransforms();
            // Run through frame 9 (refreshes cache to y = -0.35) and beyond.
            var buf = new ParticleSystem.Particle[2];
            float minY = float.PositiveInfinity;
            bool bounced = false;
            for (int f = 5; f < 40 && !bounced; f++)
            {
                Frame();
                Assert.Equal(2, ps.GetParticles(buf));
                if (buf[0].position.y < minY) minY = buf[0].position.y;
                bounced = buf[0].velocity.y > 0f && buf[1].velocity.y > 0f;
            }
            Assert.True(bounced);
            // Particle passed y = 0 and bounced near the updated plane at y = -0.35.
            Assert.True(minY < -0.1f, $"expected bounce below y=0, minY={minY}");
        }

        [Fact]
        public void UnmeasuredReleaseRetainsPriorVoxelCacheBehavior()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.ParticleCollisionVoxelCacheMeasured);

            // Unmeasured family does not clamp voxelSize on assignment and clears cache on voxelSize change.
            var ps = Dropping(ParticleSystemCollisionQuality.Low, height: 0.45f, speed: 2.0f, count: 1);
            var c = ps.collision;
            c.voxelSize = 0f;
            Assert.Equal(0f, c.voxelSize);
            c.voxelSize = 0.5f;
            var box = m_Objects[0] as GameObject;
            ps.Play();
            for (int f = 0; f < 5; f++) Frame();
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            c.voxelSize = 1.0f;
            for (int f = 5; f < 16; f++) Frame();
            Assert.True(Only(ps).velocity.y < 0f);

            // Unmeasured family does not round ray budget up to a multiple of four.
            QualitySettings.particleRaycastBudget = 1;
            var med = SpreadDropping(ParticleSystemCollisionQuality.Medium, count: 6, height: 0.45f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            var wideBox = m_Objects[m_Objects.Count - 2] as GameObject;
            med.Play();
            Frame();
            QualitySettings.particleRaycastBudget = 0;
            wideBox.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 1; f < 10; f++) Frame();
            var buf = new ParticleSystem.Particle[6];
            Assert.Equal(6, med.GetParticles(buf));
            int bounced = 0;
            for (int i = 0; i < 6; i++)
                if (buf[i].velocity.y > 0f) bounced++;
            Assert.Equal(1, bounced);
        }
    }
}
