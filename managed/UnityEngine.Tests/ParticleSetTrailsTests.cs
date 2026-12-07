using System.Collections.Generic;
using System.Linq;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>ParticleSystem.GetTrails/SetTrails (Scripting API 6000.0): SetTrails restores the
    /// state stored by an earlier GetTrails, together with SetParticles and SetPlaybackState.
    /// Measured in 6000.0.71f1 (tests/projects/particletrails api/*, tests/projects/particletrailsbake):
    /// trails are restored by particle index, also into another system; GetTrails returns the trail
    /// storage size (multiple-of-32 particle slots times power-of-two points per trail, never
    /// shrinking), which also becomes the Trails' capacity when that is smaller; SetTrails throws
    /// NullReferenceException on default(Trails) and clears active trails on a presized empty Trails
    /// (unmeasured release families log an error instead).</summary>
    public class ParticleSetTrailsTests
    {
        static ParticleSystem Make(string name, bool dieWithParticles)
        {
            var go = new GameObject(name); go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            ps.useAutoRandomSeed = false; ps.randomSeed = 12345;
            var m = ps.main; m.playOnAwake = false; m.startSpeed = 3; m.startLifetime = 2.013f; m.startSize = .3f;
            var e = ps.emission; e.rateOverTime = 4;
            var s = ps.shape; s.enabled = true; s.shapeType = ParticleSystemShapeType.Circle;
            s.radius = .1f; s.arcMode = ParticleSystemShapeMultiModeValue.Loop; s.arcSpeed = .7f;
            var v = ps.velocityOverLifetime; v.enabled = true; v.orbitalZ = 1.5f;
            var t = ps.trails; t.enabled = true; t.lifetime = .5f; t.minVertexDistance = .05f; t.widthOverTrail = .5f;
            t.dieWithParticles = dieWithParticles;
            go.SetActive(true);
            Step(ps, 30, true);
            return ps;
        }

        static void Step(ParticleSystem ps, int steps, bool restartFirst = false)
        {
            for (int i = 0; i < steps; i++) ps.Simulate(1f / 30f, true, restartFirst && i == 0, false);
        }

        sealed class Scene : System.IDisposable
        {
            readonly List<Object> m_Objects = new List<Object>();
            internal readonly Camera Camera;

            internal Scene()
            {
                var cameraObject = Track(new GameObject("set-trails-camera"));
                Camera = cameraObject.AddComponent<Camera>();
                Camera.transform.position = new Vector3(0, 0, -6); Camera.fieldOfView = 40; Camera.aspect = 1;
            }

            internal ParticleSystem NewSystem(string name, bool dieWithParticles = true) =>
                Track(Make(name, dieWithParticles).gameObject).GetComponent<ParticleSystem>();

            T Track<T>(T o) where T : Object { m_Objects.Add(o); return o; }

            public void Dispose() { foreach (var o in m_Objects) Object.DestroyImmediate(o); }
        }

        /// <summary>The baked trail mesh: every vertex, uv, color and index.</summary>
        static (Vector3[] Vertices, Vector2[] Uv, Color32[] Colors, int[] Indices) Bake(ParticleSystem ps, Camera camera)
        {
            var mesh = new Mesh();
            try
            {
                ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mesh, camera,
                    ParticleSystemBakeMeshOptions.BakePosition | ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                return (mesh.vertices, mesh.uv, mesh.colors32, mesh.triangles);
            }
            finally { Object.DestroyImmediate(mesh); }
        }

        static void SameBake((Vector3[] Vertices, Vector2[] Uv, Color32[] Colors, int[] Indices) expected,
            (Vector3[] Vertices, Vector2[] Uv, Color32[] Colors, int[] Indices) actual)
        {
            Assert.Equal(expected.Vertices.Length, actual.Vertices.Length);
            for (int i = 0; i < expected.Vertices.Length; i++)
                Assert.True((expected.Vertices[i] - actual.Vertices[i]).magnitude <= 1e-5f,
                    $"vertex {i}: {expected.Vertices[i]} != {actual.Vertices[i]}");
            Assert.Equal(expected.Uv.Length, actual.Uv.Length);
            for (int i = 0; i < expected.Uv.Length; i++)
                Assert.True((expected.Uv[i] - actual.Uv[i]).magnitude <= 1e-5f,
                    $"uv {i}: {expected.Uv[i]} != {actual.Uv[i]}");
            Assert.Equal(expected.Colors, actual.Colors);
            Assert.Equal(expected.Indices, actual.Indices);
        }

        /// <summary>Each particle's trail points, in particle order (null for a particle without one).</summary>
        static List<Vector3[]> TrailPoints(ParticleSystem ps) => Enumerable.Range(0, ps.m_Count)
            .Select(i => ps.m_Particles[i].m_TrailId > 0 ? ps.m_TrailList[ps.m_Particles[i].m_TrailId - 1]?.Points.ToArray() : null).ToList();

        static ParticleSystem.Particle[] Particles(ParticleSystem ps)
        {
            var buffer = new ParticleSystem.Particle[ps.main.maxParticles];
            int n = ps.GetParticles(buffer);
            return buffer.Take(n).ToArray();
        }

        /// <summary>Records the SetTrails errors and forwards every call to the original handler.</summary>
        sealed class ErrorCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Errors = new List<string>();

            internal ErrorCapture(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Error)
                {
                    string message = args == null || args.Length == 0 ? format
                        : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args);
                    if (message.Contains("ParticleSystem.SetTrails")) Errors.Add(message);
                }
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(System.Exception exception, Object context) => m_Inner.LogException(exception, context);
        }

        /// <summary>The SetTrails errors logged while <paramref name="action"/> runs. Unbound
        /// diagnostics ("Unbound: ...") never reach Application's log callbacks, so they are read
        /// at the logger's handler, which is restored afterwards.</summary>
        static List<string> SetTrailsErrors(System.Action action)
        {
            var logger = Debug.unityLogger;
            var previousHandler = logger.logHandler;
            bool previousEnabled = logger.logEnabled;
            var previousFilter = logger.filterLogType;
            var capture = new ErrorCapture(previousHandler);
            logger.logHandler = capture;
            logger.logEnabled = true;
            logger.filterLogType = LogType.Log;
            try { action(); }
            finally
            {
                logger.logHandler = previousHandler;
                logger.logEnabled = previousEnabled;
                logger.filterLogType = previousFilter;
            }
            return capture.Errors;
        }

        /// <summary>Steps until a particle has died and left its trail fading.</summary>
        static void StepUntilATrailFades(ParticleSystem ps)
        {
            for (int i = 0; i < 90 && !ps.m_TrailList.Any(t => t != null && t.Orphan); i++) Step(ps, 1);
            Assert.Contains(ps.m_TrailList, t => t != null && t.Orphan);
        }

        [Fact]
        public void RoundTripLeavesTheBakedTrailsAndLaterSimulationUnchanged()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-round-trip");
            var twin = scene.NewSystem("set-trails-round-trip-twin");
            var before = Bake(ps, scene.Camera);
            SameBake(before, Bake(twin, scene.Camera));

            var errors = SetTrailsErrors(() =>
            {
                ps.SetTrails(ps.GetTrails());
                var trails = new ParticleSystem.Trails();
                ps.GetTrails(ref trails);
                ps.SetTrails(trails);
            });

            Assert.Empty(errors);
            SameBake(before, Bake(ps, scene.Camera));
            Step(ps, 20); Step(twin, 20);
            SameBake(Bake(twin, scene.Camera), Bake(ps, scene.Camera));
            Assert.Equal(TrailPoints(twin), TrailPoints(ps));
        }

        [Fact]
        public void SetTrailsOfAnEarlierCaptureRestoresThoseTrails()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-restore");
            var bakedThen = Bake(ps, scene.Camera);
            var pointsThen = TrailPoints(ps);
            var particles = Particles(ps);
            var state = ps.GetPlaybackState();
            var trails = ps.GetTrails();

            Step(ps, 15);
            Assert.NotEqual(pointsThen, TrailPoints(ps));
            Assert.NotEqual(bakedThen.Vertices, Bake(ps, scene.Camera).Vertices);

            ps.SetParticles(particles);
            ps.SetPlaybackState(state);
            ps.SetTrails(trails);
            Assert.Equal(pointsThen, TrailPoints(ps));
            SameBake(bakedThen, Bake(ps, scene.Camera));

            // The capture is applied as a copy: it restores the same trails again later.
            Step(ps, 15);
            ps.SetParticles(particles);
            ps.SetPlaybackState(state);
            ps.SetTrails(trails);
            Assert.Equal(pointsThen, TrailPoints(ps));
            SameBake(bakedThen, Bake(ps, scene.Camera));
        }

        [Fact]
        public void ARestoreAfterSetParticlesDroppedCarriersGivesEachIndexTheTrailCapturedThere()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-fading", dieWithParticles: false);
            StepUntilATrailFades(ps);
            var pointsThen = TrailPoints(ps);
            var particles = Particles(ps);
            // The dead particle that carries the fading trail is exported at zero lifetime, and
            // SetParticles drops it (measured): the particles after it move down an index.
            Assert.Contains(particles, p => p.IsTrailCarrier);
            var trails = ps.GetTrails();

            Step(ps, 10);
            var errors = SetTrailsErrors(() =>
            {
                ps.SetParticles(particles);
                ps.SetTrails(trails);
            });

            Assert.Empty(errors);
            Assert.True(ps.particleCount < particles.Length);
            Assert.Equal(pointsThen.Take(ps.particleCount), TrailPoints(ps));
        }

        [Fact]
        public void ARoundTripWhileATrailFadesIsAcceptedAndChangesNothing()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-fading-round-trip", dieWithParticles: false);
            StepUntilATrailFades(ps);
            var baked = Bake(ps, scene.Camera);
            var points = TrailPoints(ps);

            // The carrier of the fading trail is still there: GetTrails then SetTrails, without
            // SetParticles, is accepted.
            var errors = SetTrailsErrors(() => ps.SetTrails(ps.GetTrails()));

            Assert.Empty(errors);
            Assert.Equal(points, TrailPoints(ps));
            SameBake(baked, Bake(ps, scene.Camera));
        }

        [Fact]
        public void TrailsOfAnotherSystemAreRestoredByParticleIndex()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-target");
            var other = scene.NewSystem("set-trails-other");
            Step(other, 10);
            var foreign = other.GetTrails();
            var foreignPoints = TrailPoints(other);
            Step(ps, 4);
            Assert.NotEqual(foreignPoints.Take(ps.particleCount), TrailPoints(ps));

            var errors = SetTrailsErrors(() => ps.SetTrails(foreign));

            Assert.Empty(errors);
            int n = System.Math.Min(ps.particleCount, foreignPoints.Count);
            Assert.True(n > 0);
            Assert.Equal(foreignPoints.Take(n), TrailPoints(ps).Take(n));
        }

        [Fact]
        public void StaleTrailsGoToTheCurrentParticlesByIndex()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-stale-measured");
                var pointsThen = TrailPoints(ps);
                var stale = ps.GetTrails();
                Step(ps, 15);
                Assert.True(ps.particleCount > pointsThen.Count);

                var errors = SetTrailsErrors(() => ps.SetTrails(stale));

                Assert.Empty(errors);
                var restored = TrailPoints(ps);
                for (int i = 0; i < restored.Count; i++)
                {
                    if (i < pointsThen.Count) Assert.Equal(pointsThen[i], restored[i]);
                    else Assert.Empty(restored[i]);
                }
                // Live slots cleared past the capture resume recording on the next step.
                Step(ps, 2);
                var continued = TrailPoints(ps);
                Assert.NotEmpty(continued[pointsThen.Count]);
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-stale-unmeasured");
                var pointsThen = TrailPoints(ps);
                var stale = ps.GetTrails();
                Step(ps, 15);
                var after = TrailPoints(ps);

                var errors = SetTrailsErrors(() => ps.SetTrails(stale));

                Assert.Empty(errors);
                var restored = TrailPoints(ps);
                for (int i = 0; i < restored.Count; i++)
                    Assert.Equal(i < pointsThen.Count ? pointsThen[i] : after[i], restored[i]);
            }
        }

        [Fact]
        public void SetParticlesLeavesEachTrailWithItsIndex()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-particles-trail-slots");
            var points = TrailPoints(ps);
            var particles = Particles(ps);
            Assert.True(particles.Length >= 3);
            // The same particles written in reverse: the trails stay where they were.
            System.Array.Reverse(particles);
            ps.SetParticles(particles);
            Assert.Equal(points, TrailPoints(ps));
            // A particle written past the live ones is new and starts an empty trail.
            var more = Particles(ps).Concat(new[] { particles[0] }).ToArray();
            ps.SetParticles(more);
            var now = TrailPoints(ps);
            Assert.Equal(points, now.Take(points.Count));
            Assert.Empty(now[points.Count]);
        }

        [Fact]
        public void WritingTheSameParticlesBackKeepsTheirTrailLifetimes()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-particles-trail-lifetime");
            var trails = ps.trails;
            trails.sizeAffectsLifetime = true;
            var size = ps.sizeOverLifetime;
            size.enabled = true;
            size.size = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0.1f));
            Step(ps, 20);
            var lifetimes = Enumerable.Range(0, ps.m_Count).Select(i => ps.m_TrailList[ps.m_Particles[i].m_TrailId - 1].Lifetime).ToArray();
            ps.SetParticles(Particles(ps));
            var after = Enumerable.Range(0, ps.m_Count).Select(i => ps.m_TrailList[ps.m_Particles[i].m_TrailId - 1].Lifetime).ToArray();
            Assert.Equal(lifetimes, after);
        }

        [Fact]
        public void GetTrailsReturnsTheStorageSizeThatOnlyGrows()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("get-trails-storage");
            var trails = new ParticleSystem.Trails();
            int size = ps.GetTrails(ref trails);
            // The longest trail so far, not only now, sizes the storage.
            int longest = ps.m_TrailList.Where(t => t != null).Max(t => t.Points.Count);
            Assert.True(ps.m_TrailStoragePoints >= longest);
            int slots = System.Math.Max(32, NextPowerOfTwo(ps.particleCount));
            Assert.Equal(slots * System.Math.Max(4, NextPowerOfTwo(ps.m_TrailStoragePoints)), size);
            Assert.Equal(size, trails.capacity);
            // A larger presized capacity stays.
            var presized = new ParticleSystem.Trails { capacity = size * 2 + 1 };
            Assert.Equal(size, ps.GetTrails(ref presized));
            Assert.Equal(size * 2 + 1, presized.capacity);
            // Clearing the particles keeps the storage.
            ps.Clear();
            Assert.Equal(size, ps.GetTrails(ref trails));
            // Ribbon trails keep none.
            var t = ps.trails; t.mode = ParticleSystemTrailMode.Ribbon;
            Assert.Equal(0, ps.GetTrails(ref trails));
        }

        static int NextPowerOfTwo(int n)
        {
            int p = 1;
            while (p < n) p <<= 1;
            return p;
        }

        [Fact]
        public void ATrailsThatGetTrailsNeverFilledThrowsOnMeasuredReleaseAndLogsErrorWhenUnmeasured()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-default-6000");
                var points = TrailPoints(ps);

                var ex = Assert.Throws<System.NullReferenceException>(() => ps.SetTrails(default));
                Assert.Equal("ParticleSystem.TrailData has not been initialized", ex.Message);
                Assert.Equal(points, TrailPoints(ps));
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-default-unmeasured");
                var points = TrailPoints(ps);

                var errors = SetTrailsErrors(() => ps.SetTrails(new ParticleSystem.Trails()));

                Assert.Single(errors);
                Assert.Equal(points, TrailPoints(ps));
            }
        }

        [Fact]
        public void APresizedEmptyTrailsClearsOnMeasuredReleaseAndLogsErrorWhenUnmeasured()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-presized-6000");
                var reserved = new ParticleSystem.Trails { capacity = 64 };

                var errors = SetTrailsErrors(() => ps.SetTrails(reserved));

                Assert.Empty(errors);
                Assert.Empty(Bake(ps, scene.Camera).Vertices);
                var after = ps.GetTrails();
                Assert.Equal(0, ps.GetTrails(ref after));
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                using var scene = new Scene();
                var ps = scene.NewSystem("set-trails-presized-unmeasured");
                var points = TrailPoints(ps);
                var reserved = new ParticleSystem.Trails { capacity = 64 };

                var errors = SetTrailsErrors(() => ps.SetTrails(reserved));

                Assert.Single(errors);
                Assert.Equal(points, TrailPoints(ps));
            }
        }

        [Fact]
        public void TrailsCapacityValidatesRangeAndDisabledGetTrailsPreservesExistingDataOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var neg = new ParticleSystem.Trails();
            Assert.Throws<System.ArgumentOutOfRangeException>(() => neg.capacity = -1);

            using var scene = new Scene();
            var ps = scene.NewSystem("trails-cap-disabled");
            var populated = ps.GetTrails();
            int count = ps.GetTrails(ref populated);
            Assert.True(count > 1);
            Assert.Throws<System.ArgumentOutOfRangeException>(() => populated.capacity = 1);

            var disabledGo = new GameObject("disabled-trails");
            disabledGo.SetActive(false);
            var disabled = disabledGo.AddComponent<ParticleSystem>();
            var tr = disabled.trails;
            tr.enabled = false;
            disabledGo.SetActive(true);
            try
            {
                Assert.Equal(count, disabled.GetTrails(ref populated));
                Assert.Equal(count, populated.capacity);
            }
            finally { Object.DestroyImmediate(disabledGo); }
        }

        [Fact]
        public void CapacityOnlyReservesAndAPresizedTrailsIsRefilledInPlace()
        {
            using var scene = new Scene();
            var ps = scene.NewSystem("set-trails-capacity");
            var trails = new ParticleSystem.Trails { capacity = 1 };
            ps.GetTrails(ref trails);
            Assert.True(trails.capacity >= 1);

            // A presized Trails passed again holds the newer state, whatever its capacity.
            Step(ps, 10);
            var particles = Particles(ps);
            var state = ps.GetPlaybackState();
            var pointsThen = TrailPoints(ps);
            var bakedThen = Bake(ps, scene.Camera);
            ps.GetTrails(ref trails);
            Assert.True(trails.capacity >= 1);

            Step(ps, 10);
            Assert.NotEqual(pointsThen, TrailPoints(ps));
            ps.SetParticles(particles);
            ps.SetPlaybackState(state);
            ps.SetTrails(trails);
            Assert.Equal(pointsThen, TrailPoints(ps));
            SameBake(bakedThen, Bake(ps, scene.Camera));
        }

        [Fact]
        public void GetTrailsReportsAllocatedStorageImmediatelyAfterEmitBeforeSimulate()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("trails-after-emit");
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = false;
            main.maxParticles = 512;
            main.startLifetime = 5f;
            var emission = ps.emission;
            emission.enabled = false;
            var trails = ps.trails;
            trails.enabled = true;
            go.SetActive(true);
            try
            {
                var buf = new ParticleSystem.Trails();
                ps.Emit(1);
                Assert.Equal(128, ps.GetTrails(ref buf));
                Assert.Equal(128, buf.capacity);
                ps.Emit(64);
                Assert.Equal(384, ps.GetTrails(ref buf));
                Assert.Equal(384, buf.capacity);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void RepeatedGetTrailsIntoPresizedBufferAllocatesNothing()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();
            var ps = scene.NewSystem("trails-no-alloc");
            // Warm JIT/type initialization on a throwaway buffer, then presize a fresh Trails
            // buffer and assert zero allocations on both the very first capture and every refill.
            var warmup = new ParticleSystem.Trails { capacity = 4096 };
            int expected = ps.GetTrails(ref warmup);
            Assert.True(expected > 0 && expected <= 4096);

            var buf = new ParticleSystem.Trails { capacity = 4096 };
            long beforeFirst = System.GC.GetAllocatedBytesForCurrentThread();
            int first = ps.GetTrails(ref buf);
            long firstAlloc = System.GC.GetAllocatedBytesForCurrentThread() - beforeFirst;

            long beforeRefill = System.GC.GetAllocatedBytesForCurrentThread();
            int refill = ps.GetTrails(ref buf);
            for (int i = 0; i < 7; i++)
                refill = ps.GetTrails(ref buf);
            long refillAlloc = System.GC.GetAllocatedBytesForCurrentThread() - beforeRefill;

            Assert.Equal(expected, first);
            Assert.Equal(expected, refill);
            Assert.Equal(0L, firstAlloc);
            Assert.Equal(0L, refillAlloc);
        }

        [Fact]
        public void TrailClockAccumulatesInDoubleOn6000AndFloatWhenUnmeasured()
        {
            static double AccumulatedClock(string release)
            {
                using var _ = TestRelease.Pin(release);
                var go = new GameObject("trail-clock");
                go.SetActive(false);
                var ps = go.AddComponent<ParticleSystem>();
                var main = ps.main;
                main.playOnAwake = false;
                var trails = ps.trails;
                trails.enabled = true;
                go.SetActive(true);
                try
                {
                    // 1/30f steps accumulate a measurable float-vs-double drift within 300 steps.
                    for (int i = 0; i < 300; i++) ps.Simulate(1f / 30f, true, i == 0, false);
                    return ps.m_TrailTime;
                }
                finally { Object.DestroyImmediate(go); }
            }

            double measured = AccumulatedClock(TestRelease.Measured);
            double unmeasured = AccumulatedClock(TestRelease.Unmeasured);
            Assert.Equal((float)unmeasured, unmeasured);
            Assert.NotEqual(unmeasured, measured);
        }

        [Fact]
        public void EmitCountSeedsInitialTrailPointWhileEmitParamsDoesNotOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();

            ParticleSystem MakeOne(string name)
            {
                var go = new GameObject(name);
                go.SetActive(false);
                var ps = go.AddComponent<ParticleSystem>();
                var main = ps.main;
                main.playOnAwake = false;
                main.startLifetime = 2f;
                main.startSpeed = 3f;
                main.startSize = 0.5f;
                var emission = ps.emission;
                emission.enabled = false;
                var shape = ps.shape;
                shape.enabled = false;
                var trails = ps.trails;
                trails.enabled = true;
                trails.lifetime = 1f;
                trails.minVertexDistance = 0.05f;
                go.SetActive(true);
                return ps;
            }

            var byCount = MakeOne("emit-count-trail");
            var byParams = MakeOne("emit-params-trail");
            try
            {
                byCount.Emit(1);
                byParams.Emit(new ParticleSystem.EmitParams
                {
                    position = Vector3.zero,
                    velocity = new Vector3(0f, 0f, 3f),
                    startSize = 0.5f,
                    startLifetime = 2f,
                    startColor = Color.white,
                }, 1);

                var countBefore = Bake(byCount, scene.Camera);
                var paramsBefore = Bake(byParams, scene.Camera);
                Assert.Equal(4, countBefore.Vertices.Length);
                Assert.Equal(6, countBefore.Indices.Length);
                Assert.Empty(paramsBefore.Vertices);

                for (int i = 0; i < 3; i++)
                {
                    byCount.Simulate(0.05f, false, false, false);
                    byParams.Simulate(0.05f, false, false, false);
                }
                Assert.Equal(42, Bake(byCount, scene.Camera).Indices.Length);
                Assert.Equal(36, Bake(byParams, scene.Camera).Indices.Length);
            }
            finally
            {
                Object.DestroyImmediate(byCount.gameObject);
                Object.DestroyImmediate(byParams.gameObject);
            }
        }

        [Fact]
        public void PlayAndSimulateReserveCapacityForRateOverTimeAndDistanceOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var goDist = new GameObject("reserve-dist");
            var goSim = new GameObject("reserve-sim");
            try
            {
                goDist.SetActive(false);
                var psDist = goDist.AddComponent<ParticleSystem>();
                var md = psDist.main; md.playOnAwake = false; md.maxParticles = 300; md.startLifetime = 2f;
                var ed = psDist.emission; ed.enabled = true; ed.rateOverTime = 0f; ed.rateOverDistance = 50f;
                var td = psDist.trails; td.enabled = true;
                goDist.SetActive(true);
                psDist.Play();
                psDist.Emit(1);
                var bufDist = new ParticleSystem.Trails();
                Assert.Equal(512, psDist.GetTrails(ref bufDist));

                goSim.SetActive(false);
                var psSim = goSim.AddComponent<ParticleSystem>();
                var ms = psSim.main; ms.playOnAwake = false; ms.maxParticles = 300; ms.startLifetime = 2f;
                var es = psSim.emission; es.enabled = true; es.rateOverTime = 50f; es.rateOverDistance = 0f;
                var ts = psSim.trails; ts.enabled = true;
                goSim.SetActive(true);
                psSim.Simulate(0.021f, false, true, false);
                var bufSim = new ParticleSystem.Trails();
                Assert.Equal(512, psSim.GetTrails(ref bufSim));
            }
            finally
            {
                Object.DestroyImmediate(goDist);
                Object.DestroyImmediate(goSim);
            }
        }

        [Fact]
        public void UnmeasuredTrailPointExpirationKeepsFloatBoundaryWhile6000UsesDouble()
        {
            static int PointsLeftAtBoundary(string release)
            {
                using var _ = TestRelease.Pin(release);
                var go = new GameObject("trail-expiry-boundary");
                go.SetActive(false);
                var ps = go.AddComponent<ParticleSystem>();
                var main = ps.main; main.playOnAwake = false; main.startLifetime = 1f; main.startSpeed = 0f;
                var emission = ps.emission; emission.enabled = false;
                var trails = ps.trails; trails.enabled = true; trails.lifetime = 0.9f; trails.minVertexDistance = 10f;
                go.SetActive(true);
                try
                {
                    ps.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startLifetime = 1f }, 1);
                    int link = ps.m_Particles[0].m_TrailId;
                    var trail = ps.m_TrailList[link - 1];
                    trail.Lifetime = 0.9f;
                    trail.Points.Clear();
                    trail.Times.Clear();
                    trail.Points.Add(Vector3.zero);
                    trail.Times.Add(0.1f);
                    // Make it an orphan trail so expiration is observed directly without live restart.
                    // 0.96875 and 0.03125 are exact binary floats summing to 1.0 in both float and double.
                    trail.Orphan = true;
                    ps.m_TrailTime = 0.96875;
                    ps.Simulate(0.03125f, false, false, false);
                    return trail.Points.Count;
                }
                finally { Object.DestroyImmediate(go); }
            }

            // In float: (1.0f - 0.1f) == 0.9f (kept); in double: (1.0 - (double)0.1f) > (double)0.9f (expired).
            Assert.Equal(1, PointsLeftAtBoundary(TestRelease.Unmeasured));
            Assert.Equal(0, PointsLeftAtBoundary(TestRelease.Measured));
        }

        [Fact]
        public void RestoringTrailsAfterDroppingFirstParticlePreservesOldestPointsOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();
            var ps = scene.NewSystem("trails-dropfirst-preserve");
            var m = ps.main;
            m.startLifetime = new ParticleSystem.MinMaxCurve(0.4f, 1.2f);
            ps.Clear();
            Step(ps, 30, restartFirst: true);
            var saved = Particles(ps);
            Assert.True(saved.Length >= 3);
            var state = ps.GetPlaybackState();
            var trails = ps.GetTrails();
            int expectedVerts = Bake(ps, scene.Camera).Vertices.Length;

            // Drop the first particle so trails shift onto particles with different lifetimes:
            // Unity preserves every stored trail point (interpolating only the oldest point).
            var fewer = saved.Skip(1).ToArray();
            ps.SetParticles(fewer, fewer.Length);
            ps.SetPlaybackState(state);
            ps.SetTrails(trails);
            int expectedForFewer = Enumerable.Range(0, fewer.Length).Sum(i => (ps.m_TrailList[ps.m_Particles[i].m_TrailId - 1].Points.Count + 1) * 2);
            Assert.Equal(expectedForFewer, Bake(ps, scene.Camera).Vertices.Length);

            // SetTrails before SetParticles refreshes live heads from the restored particles.
            Step(ps, 3);
            ps.SetTrails(trails);
            ps.SetParticles(saved, saved.Length);
            ps.SetPlaybackState(state);
            Assert.Equal(expectedVerts, Bake(ps, scene.Camera).Vertices.Length);
        }

        [Fact]
        public void MovingPausedLocalEmitterKeepsWorldSpaceTrailStationaryUntilSetParticlesOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();
            var go = new GameObject("trails-paused-move");
            try
            {
                var ps = go.AddComponent<ParticleSystem>();
                ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                var m = ps.main; m.playOnAwake = false; m.simulationSpace = ParticleSystemSimulationSpace.Local;
                m.startSpeed = 2f; m.startLifetime = 5f;
                var e = ps.emission; e.enabled = false;
                var sh = ps.shape; sh.enabled = false;
                var tr = ps.trails; tr.enabled = true; tr.worldSpace = true; tr.minVertexDistance = 0.1f; tr.lifetime = 1f;

                ps.Emit(1);
                ps.Simulate(0.1f, false, false, false);
                ps.Simulate(0.1f, false, false, false);
                var beforeMove = Bake(ps, scene.Camera);
                Assert.True(beforeMove.Vertices.Length >= 6);

                go.transform.position = new Vector3(3f, 2f, 1f);
                var afterMove = Bake(ps, scene.Camera);
                SameBake(beforeMove, afterMove);

                var arr = new ParticleSystem.Particle[1];
                ps.GetParticles(arr);
                ps.SetParticles(arr, 1);
                var afterSet = Bake(ps, scene.Camera);
                Assert.True((afterSet.Vertices[0] - beforeMove.Vertices[0]).magnitude > 2f);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void MixedManualEmitAndAutomaticBurstReservesAlignedBatchCapacityForTrailsAndBakeTextureOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();

            (int gt, int w, int h) RunCase(string name, int emitBefore, int burstCount)
            {
                var go = new GameObject(name);
                Texture2D vt = null;
                try
                {
                    go.SetActive(false);
                    var ps = go.AddComponent<ParticleSystem>();
                    var m = ps.main; m.playOnAwake = false; m.maxParticles = 1000; m.startLifetime = 2f;
                    var e = ps.emission; e.enabled = true; e.rateOverTime = 0f;
                    if (burstCount > 0) e.SetBursts(new[] { new ParticleSystem.Burst(0f, burstCount) });
                    var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.PerParticle; tr.ratio = 1f;
                    go.SetActive(true);
                    ps.Play();
                    if (emitBefore > 0) ps.Emit(emitBefore);
                    ps.Simulate(0.05f, false, false, false);
                    var td = new ParticleSystem.Trails();
                    int gt = ps.GetTrails(ref td);
                    ps.GetComponent<ParticleSystemRenderer>().BakeTexture(ref vt, scene.Camera, ParticleSystemBakeTextureOptions.PerParticle);
                    return (gt, vt.width, vt.height);
                }
                finally
                {
                    if (vt != null) Object.DestroyImmediate(vt);
                    Object.DestroyImmediate(go);
                }
            }

            // Mixed Emit(1) + 255 burst needs 4-aligned start (4) + 256 lanes = 260 -> 288 slots (1152) and 54x54.
            Assert.Equal((1152, 54, 54), RunCase("mixed-255", 1, 255));
            // Single-path 256 burst or Emit(256) fits in 256 slots (1024) and 54x43.
            Assert.Equal((1024, 54, 43), RunCase("burst-256", 0, 256));
            Assert.Equal((1024, 54, 43), RunCase("emit-256", 256, 0));
        }

        [Fact]
        public void PresizedGetTrailsAllocatesNothingWhenTrailStorageIsEmptyWithLiveParticlesOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("trails-empty-storage-zero-alloc");
            try
            {
                go.SetActive(false);
                var ps = go.AddComponent<ParticleSystem>();
                var m = ps.main; m.playOnAwake = false; m.maxParticles = 256; m.startLifetime = 5f;
                var e = ps.emission; e.enabled = false;
                var tr = ps.trails; tr.enabled = false;
                go.SetActive(true);

                ps.Emit(64);
                Assert.Equal(64, ps.particleCount);
                tr.enabled = true;

                // Warm up JIT/type init on a throwaway buffer, then capture into a fresh capacity-1 Trails.
                var warmup = new ParticleSystem.Trails { capacity = 1 };
                Assert.Equal(0, ps.GetTrails(ref warmup));

                var fresh = new ParticleSystem.Trails { capacity = 1 };
                long before = System.GC.GetAllocatedBytesForCurrentThread();
                int count = ps.GetTrails(ref fresh);
                long alloc = System.GC.GetAllocatedBytesForCurrentThread() - before;

                Assert.Equal(0, count);
                Assert.Equal(0L, alloc);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void PostStepRatioDropFirstEvaluatesRatioPerStepOn6000AndPreservesLegacyOnUnmeasured()
        {
            static int[] Run(string release)
            {
                using var _ = TestRelease.Pin(release);
                using var scene = new Scene();
                var ps = scene.NewSystem("trails-ratio-dropfirst-poststep");
                var tr = ps.trails;
                tr.ratio = 0.5f;
                tr.lifetime = 0.6f;
                tr.minVertexDistance = 0.05f;
                var m = ps.main; m.startLifetime = 1.5f;
                var e = ps.emission; e.enabled = false;
                ps.Clear();
                for (int i = 0; i < 6; i++)
                    ps.Emit(new ParticleSystem.EmitParams
                    {
                        position = new Vector3(0f, i * 0.4f, 0f),
                        velocity = new Vector3(1.5f + i * 0.2f, 0.1f, 0f),
                        startLifetime = 1.5f,
                        startSize = 0.5f,
                        randomSeed = (uint)(901 + i),
                    }, 1);
                for (int s = 0; s < 6; s++) ps.Simulate(0.05f, true, false, false);

                var saved = Particles(ps);
                var state = ps.GetPlaybackState();
                var trails = ps.GetTrails();
                var fewer = saved.Skip(1).ToArray();
                ps.SetParticles(fewer, fewer.Length);
                ps.SetPlaybackState(state);
                ps.SetTrails(trails);

                var counts = new int[3];
                for (int s = 0; s < 3; s++)
                {
                    ps.Simulate(0.05f, true, false, false);
                    counts[s] = Bake(ps, scene.Camera).Vertices.Length;
                }
                return counts;
            }

            // On 6000.0, per-step ratio evaluation stops recording on shifted slots failing ratio
            // and starts recording on slots passing ratio (tests/projects/particletrailsbake
            // trails.ratio.dropfirst.poststep.0..2).
            var measured = Run(TestRelease.Measured);
            var unmeasured = Run(TestRelease.Unmeasured);
            Assert.NotEqual(measured, unmeasured);
            Assert.True(measured[1] >= measured[0] && measured[2] >= measured[1], $"Expected non-decreasing measured vertex counts across post-step updates, got [{string.Join(", ", measured)}]");
        }

        [Fact]
        public void DynamicTrailRatioAndAnimatedLifetimeCurveTakeEffectPerStepOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();
            var ps = scene.NewSystem("trails-dynamic-ratio");
            var e = ps.emission; e.enabled = false;
            var tr = ps.trails;
            tr.ratio = 0f;
            tr.lifetime = 0.4f;
            tr.minVertexDistance = 0.02f;
            ps.Clear();
            for (int i = 0; i < 4; i++)
                ps.Emit(new ParticleSystem.EmitParams
                {
                    position = new Vector3(0f, i * 0.5f, 0f),
                    velocity = new Vector3(2f, 0f, 0f),
                    startLifetime = 2f,
                    startSize = 0.5f,
                    randomSeed = (uint)(920 + i),
                }, 1);

            for (int s = 0; s < 2; s++) ps.Simulate(0.05f, true, false, false);
            Assert.Empty(Bake(ps, scene.Camera).Vertices);

            tr.ratio = 1f;
            for (int s = 0; s < 3; s++) ps.Simulate(0.05f, true, false, false);
            int raisedVerts = Bake(ps, scene.Camera).Vertices.Length;
            Assert.True(raisedVerts > 0);

            // Lowering ratio to 0 stops adding new trail points (vertex count stays bounded as
            // points expire instead of growing).
            tr.ratio = 0f;
            for (int s = 0; s < 3; s++) ps.Simulate(0.05f, true, false, false);
            int loweredVerts = Bake(ps, scene.Camera).Vertices.Length;
            Assert.Equal(raisedVerts, loweredVerts);

            // Animated trail lifetime curve shrinks lifetime as the particle ages:
            // matches Unity 6000.0.71f1 trails.lifetime.curve.8 (34 verts) -> .12 (24 verts).
            var curvePs = scene.NewSystem("trails-lifetime-curve");
            var ce = curvePs.emission; ce.enabled = false;
            var ct = curvePs.trails;
            ct.ratio = 1f;
            ct.minVertexDistance = 0.02f;
            ct.lifetime = new ParticleSystem.MinMaxCurve(1f, new AnimationCurve(new Keyframe(0f, 0.8f), new Keyframe(1f, 0.15f)));
            ct.sizeAffectsLifetime = true;
            var sol = curvePs.sizeOverLifetime;
            sol.enabled = true;
            sol.size = new ParticleSystem.MinMaxCurve(1f, new AnimationCurve(new Keyframe(0f, 1f), new Keyframe(1f, 0.4f)));
            curvePs.Clear();
            curvePs.Emit(new ParticleSystem.EmitParams
            {
                position = Vector3.zero,
                velocity = new Vector3(2f, 0.3f, 0f),
                startLifetime = 1f,
                startSize = 1f,
                randomSeed = 940u,
            }, 1);
            int midVerts = 0;
            for (int s = 1; s <= 12; s++)
            {
                curvePs.Simulate(0.05f, true, false, false);
                if (s == 8) midVerts = Bake(curvePs, scene.Camera).Vertices.Length;
            }
            int agedVerts = Bake(curvePs, scene.Camera).Vertices.Length;
            Assert.Equal(34, midVerts);
            Assert.Equal(24, agedVerts);
        }

        [Fact]
        public void TwoPointNewbornSubMicroDeltaUsesSegmentDirectionOn6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var scene = new Scene();
            var ps = scene.NewSystem("trails-2pt-cutoff");
            var e = ps.emission; e.enabled = false;
            var tr = ps.trails;
            tr.ratio = 1f;
            tr.lifetime = 1f;
            tr.minVertexDistance = 1f;
            ps.Clear();
            ps.Emit(new ParticleSystem.EmitParams
            {
                position = Vector3.zero,
                velocity = new Vector3(0f, 1e-6f, 0f),
                startLifetime = 2f,
                startSize = 0.5f,
                randomSeed = 123u,
            }, 1);
            ps.Simulate(0.05f, true, false, false);

            var mesh = Bake(ps, scene.Camera);
            Assert.Equal(4, mesh.Vertices.Length);
            // Movement along +Y by 5e-8 (sqrMagnitude 2.5e-15 >= 1e-30f, below Vector3 != 1e-10f)
            // offsets the quad width horizontally (+X/-X), not vertically (+Y/-Y).
            float dx = Mathf.Abs(mesh.Vertices[0].x - mesh.Vertices[1].x);
            float dy = Mathf.Abs(mesh.Vertices[0].y - mesh.Vertices[1].y);
            Assert.True(dx > dy * 10f, $"Expected horizontal quad side for +Y micro-delta, got dx={dx}, dy={dy}");

            // Exact zero delta falls back to camera +X direction, producing a vertically oriented quad.
            ps.Clear();
            ps.Emit(new ParticleSystem.EmitParams
            {
                position = Vector3.zero,
                velocity = Vector3.zero,
                startLifetime = 2f,
                startSize = 0.5f,
                randomSeed = 124u,
            }, 1);
            ps.Simulate(0.05f, true, false, false);
            var zeroMesh = Bake(ps, scene.Camera);
            Assert.Equal(4, zeroMesh.Vertices.Length);
            float zdx = Mathf.Abs(zeroMesh.Vertices[0].x - zeroMesh.Vertices[1].x);
            float zdy = Mathf.Abs(zeroMesh.Vertices[0].y - zeroMesh.Vertices[1].y);
            Assert.True(zdy > zdx * 10f, $"Expected vertical fallback quad for zero delta, got dx={zdx}, dy={zdy}");
        }

        [Fact]
        public void RibbonSmoothingWidthIgnoresStartSizeWhenSizeAffectsWidthIsFalseOn6000()
        {
            static Vector3[] BakeCurvedRibbon(string release, float startSize)
            {
                using var _ = TestRelease.Pin(release);
                using var scene = new Scene();
                var ps = scene.NewSystem("ribbon-smoothing-width");
                var m = ps.main; m.maxParticles = 64; m.startLifetime = 10f; m.startSpeed = 0f; m.startSize = startSize;
                var e = ps.emission; e.enabled = false;
                var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.Ribbon; tr.widthOverTrail = 0.25f; tr.sizeAffectsWidth = false;
                ps.Clear();
                var arr = new ParticleSystem.Particle[24];
                for (int i = 0; i < arr.Length; i++)
                {
                    arr[i] = new ParticleSystem.Particle
                    {
                        position = new Vector3(i * 0.15f, Mathf.Sin(i * 0.2f) * 0.5f, 0f),
                        startLifetime = 10f,
                        remainingLifetime = 10f - i * 0.05f,
                        startSize = startSize,
                        startColor = new Color32(255, 255, 255, 255),
                        randomSeed = (uint)(960 + i),
                    };
                }
                ps.SetParticles(arr, arr.Length);
                return Bake(ps, scene.Camera).Vertices;
            }

            var small = BakeCurvedRibbon(TestRelease.Measured, 0.2f);
            var large = BakeCurvedRibbon(TestRelease.Measured, 2.0f);
            Assert.Equal(small.Length, large.Length);
            for (int i = 0; i < small.Length; i++)
                Assert.True((small[i] - large[i]).magnitude <= 1e-5f, $"Vertex {i} differed: {small[i]} vs {large[i]}");

            var unmeasuredSmall = BakeCurvedRibbon(TestRelease.Unmeasured, 0.2f);
            var unmeasuredLarge = BakeCurvedRibbon(TestRelease.Unmeasured, 2.0f);
            Assert.Contains(Enumerable.Range(0, unmeasuredSmall.Length), i => (unmeasuredSmall[i] - unmeasuredLarge[i]).magnitude > 1e-3f);
        }
    }
}
