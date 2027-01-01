using System;
using System.Diagnostics;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed unsafe partial class PhysicsHotpathTests
    {
        // Timings are diagnostic only. Gate on actual visits, allocations and query results.
        (long visits, long bytes) Measure(string operation, int count, Action run, Func<long> visits)
        {
            for (int i = 0; i < 100; i++) run();
            var ticks = new long[count];
            long start = visits();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < count; i++)
            {
                long t = Stopwatch.GetTimestamp();
                run();
                ticks[i] = Stopwatch.GetTimestamp() - t;
            }
            long bytes = GC.GetAllocatedBytesForCurrentThread() - before;
            long scanned = visits() - start;
            Array.Sort(ticks);
            double us = 1e6 / Stopwatch.Frequency;
            m_Output.WriteLine($"{operation} x{count}: {scanned} visits, {bytes} B, p50 {ticks[count / 2] * us:F3} us, p95 {ticks[count * 95 / 100] * us:F3} us");
            return (scanned, bytes);
        }

        [Theory]
        [InlineData(0)]
        [InlineData(3)]
        public void UnchangedQueriesSkipMigration(int locals)
        {
            var active = SceneManager.GetActiveScene();
            var origin = new Vector3(1000f, 10f, 0f);
            try
            {
                for (int s = 0; s <= locals; s++)
                {
                    if (s > 0) SceneManager.SetActiveScene(CreateIsolatedScene("Queries"));
                    for (int i = 0; i < 256; i++)
                    {
                        var go = Make("Body", origin + new Vector3(i * 2f, -10f, 0f));
                        go.AddComponent<Rigidbody>();
                        go.AddComponent<SphereCollider>();
                    }
                }
            }
            finally { SceneManager.SetActiveScene(active); }
            Physics.SyncTransforms();
            int hits = 0;
            var (scans, bytes) = Measure($"Raycast ({locals} locals)", 1000,
                () => { if (Physics.Raycast(origin, Vector3.down, 20f)) hits++; },
                () => PhysicsWorld.s_MigrationScans);
            Assert.Equal(1100, hits);
            Assert.Equal(0, scans);
            Assert.Equal(0, bytes);
        }

        [Theory]
        [InlineData(0)]
        [InlineData(64)]
        public void VolumeEffectorsScanPairsOnce(int effectors)
        {
            const int pairs = 320, steps = 100;
            var scene = SceneManager.CreateScene("Volumes" + Guid.NewGuid().ToString("N"),
                new CreateSceneParameters(LocalPhysicsMode.Physics2D));
            m_LocalScenes.Add(scene);
            var active = SceneManager.GetActiveScene();
            SceneManager.SetActiveScene(scene);
            Collider2D sample = null;
            try
            {
                for (int i = 0; i < pairs; i++)
                {
                    var position = new Vector3(i * 3f, 0f, 0f);
                    var go = Make("Volume", position);
                    sample = go.AddComponent<BoxCollider2D>();
                    sample.isTrigger = true;
                    if (i < effectors)
                    {
                        sample.usedByEffector = true;
                        switch (i % 3)
                        {
                            case 0: go.AddComponent<AreaEffector2D>().forceMagnitude = 0f; break;
                            case 1: go.AddComponent<PointEffector2D>().forceMagnitude = 0f; break;
                            case 2: go.AddComponent<BuoyancyEffector2D>(); break;
                        }
                    }
                    var target = Make("Target", position);
                    target.AddComponent<Rigidbody2D>().gravityScale = 0f;
                    target.AddComponent<BoxCollider2D>();
                }
            }
            finally { SceneManager.SetActiveScene(active); }
            var physics = scene.GetPhysicsScene2D();
            Assert.True(physics.Simulate(Dt));
            Assert.Equal(pairs, Physics2DWorld.ContactPairsOf(sample).Count);
            var (visits, bytes) = Measure($"Simulate ({effectors} effectors)", steps, () => physics.Simulate(Dt),
                () => Physics2DWorld.s_EffectorPairVisits);
            Assert.Equal(pairs, Physics2DWorld.ContactPairsOf(sample).Count);
            using (Physics2DWorld.Enter(Physics2DWorld.SpaceOfCollider(sample)))
            {
                var pass = Measure($"AfterStep ({effectors} effectors)", steps, () => Physics2DEffectors.AfterStep(Dt),
                    () => Physics2DWorld.s_EffectorPairVisits);
                Assert.Equal(visits, pass.visits);
                Assert.Equal(0, pass.bytes);
            }
            Assert.Equal(effectors == 0 ? 0 : steps * pairs, visits);
            Assert.Equal(0, bytes);
        }
    }
}
