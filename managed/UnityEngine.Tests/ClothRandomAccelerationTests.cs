using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for <see cref="Cloth.randomAcceleration"/> and per-particle
    /// acceleration distribution matching Unity 6000.0.71f1 (<c>tests/projects/clothrandomaccel</c>).</summary>
    [Collection("Frames")]
    public sealed class ClothRandomAccelerationTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(logType + ":" + string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Lines.Add("Exception:" + exception.Message);
        }

        [Fact]
        public void SampleClothAccelerationMatchesInitialSeedAndIsolatesUnityRandom()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            ClothWorld.ResetClothRandom();

            // Verify UnityEngine.Random state is completely untouched by cloth draws.
            Random.InitState(777);
            float expectedUnity = Random.value;
            Random.InitState(777);

            // Independently computed first draw from seed 49415 (0xc107) with ext=(4,-1,2), rand=(10,5,-8).
            var actual = ClothWorld.SampleClothAcceleration(new Vector3(4f, -1f, 2f), new Vector3(10f, 5f, -8f));
            Assert.Equal(13.8408775f, actual.x, 5);
            Assert.Equal(2.50533581f, actual.y, 5);
            Assert.Equal(1.20265102f, actual.z, 5);
            Assert.Equal(expectedUnity, Random.value);

            // Zero randomAcceleration still advances the cloth RNG by 3 draws and returns exact externalAcceleration.
            var zeroRand = ClothWorld.SampleClothAcceleration(new Vector3(1f, 2f, 3f), Vector3.zero);
            Assert.Equal(new Vector3(1f, 2f, 3f), zeroRand);

            // Third draw (draws 6..8 from seed 49415) with ext=(0,0,0), rand=(6,3,9).
            var third = ClothWorld.SampleClothAcceleration(Vector3.zero, new Vector3(6f, 3f, 9f));
            Assert.Equal(-5.20790005f, third.x, 5);
            Assert.Equal(0.00375175476f, third.y, 5);
            Assert.Equal(1.98393035f, third.z, 5);

            // Distribution stays strictly within [-|rand|, +|rand|] over many draws and exercises both signs.
            bool seenPos = false, seenNeg = false;
            for (int i = 0; i < 200; i++)
            {
                var sample = ClothWorld.SampleClothAcceleration(Vector3.zero, new Vector3(5f, 3f, 7f));
                Assert.InRange(sample.x, -5f, 5f);
                Assert.InRange(sample.y, -3f, 3f);
                Assert.InRange(sample.z, -7f, 7f);
                if (sample.x > 0f) seenPos = true;
                if (sample.x < 0f) seenNeg = true;
            }
            Assert.True(seenPos && seenNeg);
        }

        [Fact]
        public void ResolveStepParticleAccelerationHandlesExactZeroSubEpsilonAndFrameRotation()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            ClothWorld.ResetClothRandom();

            // Exact zero clears particle accelerations.
            Assert.False(Cloth.ResolveStepParticleAcceleration(Vector3.zero, Vector3.zero, Quaternion.identity, out var cleared));
            Assert.Equal(Vector3.zero, cleared);

            // Sub-epsilon non-zero acceleration must NOT be treated as zero (exact componentwise check).
            Assert.True(Cloth.ResolveStepParticleAcceleration(new Vector3(1e-6f, 0f, 0f), Vector3.zero, Quaternion.identity, out var tiny));
            Assert.Equal(1e-6f, tiny.x);
            Assert.Equal(0f, tiny.y);
            Assert.Equal(0f, tiny.z);

            // World acceleration (0, 0, 5) rotated into a +90 deg Y frame becomes (-5, 0, 0).
            var rot90Y = Quaternion.Euler(0f, 90f, 0f);
            Assert.True(Cloth.ResolveStepParticleAcceleration(new Vector3(0f, 0f, 5f), Vector3.zero, rot90Y, out var local));
            Assert.Equal(-5f, local.x, 4);
            Assert.Equal(0f, local.y, 4);
            Assert.Equal(0f, local.z, 4);

            // Multi-fixed-step frame runs a single accumulated-dt cloth update on measured 6000.0,
            // and preserves the legacy per-fixed-step loop on unmeasured release families.
            ClothWorld.ResolveStepSchedule(3, 0.06f, 0.02f, out int measuredIter, out float measuredDt);
            Assert.Equal(1, measuredIter);
            Assert.Equal(0.06f, measuredDt);
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                ClothWorld.ResolveStepSchedule(3, 0.06f, 0.02f, out int unmeasuredIter, out float unmeasuredDt);
                Assert.Equal(3, unmeasuredIter);
                Assert.Equal(0.02f, unmeasuredDt);
            }
        }

        [Fact]
        public void EffectiveConfigureGravityUsesReleaseFamilyAndWarnsWhenUnmeasured()
        {
            Vector3 origClothGrav = Physics.clothGravity;
            Vector3 origPhysGrav = Physics.gravity;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            const string key = "UnityEngine.Cloth.randomAcceleration";
            Stubs.Forget(key);
            try
            {
                Physics.gravity = new Vector3(0f, -9.81f, 0f);
                Physics.clothGravity = new Vector3(0f, -9.81f, 0f);

                // Measured release: Configure passes only gravity (external/random go via particle accelerations)
                // with no warning and no UnityEngine.Random consumption.
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Random.InitState(1234);
                    float expectedNext = Random.value;
                    Random.InitState(1234);

                    var g = Cloth.EffectiveConfigureGravity(true, new Vector3(4f, 0f, -2f), new Vector3(3f, 2f, 1f));
                    Assert.Equal(new Vector3(0f, -9.81f, 0f), g);
                    Assert.Equal(Vector3.zero, Cloth.EffectiveConfigureGravity(false, new Vector3(4f, 0f, -2f), new Vector3(3f, 2f, 1f)));
                    Assert.Equal(expectedNext, Random.value);
                    Assert.Empty(capture.Lines);
                }

                // Unmeasured release: keeps legacy gravity fallback and emits loud Stubs.Ignored notice.
                capture.Lines.Clear();
                Stubs.Forget(key);
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Random.InitState(1234);
                    float rx = Random.Range(-1f, 1f);
                    float ry = Random.Range(-1f, 1f);
                    float rz = Random.Range(-1f, 1f);
                    Random.InitState(1234);

                    var ext = new Vector3(4f, 0f, -2f);
                    var rand = new Vector3(3f, 2f, 1f);
                    var g = Cloth.EffectiveConfigureGravity(true, ext, rand);
                    var expected = new Vector3(0f, -9.81f, 0f) + ext + Vector3.Scale(rand, new Vector3(rx, ry, rz));
                    Assert.Equal(expected.x, g.x, 5);
                    Assert.Equal(expected.y, g.y, 5);
                    Assert.Equal(expected.z, g.z, 5);
                    Assert.Contains(capture.Lines, l => l.Contains(key));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget(key);
                Physics.gravity = origPhysGrav;
                Physics.clothGravity = origClothGrav;
            }
        }
    }
}
