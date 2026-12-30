using System;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>A system whose emitted particles all died is stopped, not reset: non-restarting
    /// Simulate calls keep its clock running, also through the call its last particle dies in
    /// (Unity 6000.0.71f1, tests/projects/subemitters death/*/parent).</summary>
    public class ParticleStoppedClockTests : IDisposable
    {
        readonly string m_Version = ProjectInfo.UnityVersion;
        GameObject m_Object;

        public ParticleStoppedClockTests() => ProjectInfo.UnityVersion = "6000.0.71f1";

        public void Dispose()
        {
            if (m_Object != null) Object.DestroyImmediate(m_Object);
            ProjectInfo.UnityVersion = m_Version;
        }

        ParticleSystem Make()
        {
            m_Object = new GameObject("particles");
            m_Object.SetActive(false);
            var ps = m_Object.AddComponent<ParticleSystem>();
            var main = ps.main; main.playOnAwake = false; main.loop = true; main.duration = 5f;
            var emission = ps.emission; emission.rateOverTime = 0f;
            var shape = ps.shape; shape.enabled = false;
            m_Object.SetActive(true);
            return ps;
        }

        [Fact]
        public void TheClockOfASystemWhoseEmittedParticlesDiedKeepsRunning()
        {
            var ps = Make();
            ps.Emit(new ParticleSystem.EmitParams { startLifetime = 0.123f }, 1);
            for (int step = 1; step <= 6; step++)
            {
                ps.Simulate(0.05f, true, false, false);
                Assert.Equal(0.05f * step, ps.time, 4);
            }
            Assert.Equal(0, ps.particleCount);
            Assert.False(ps.isPlaying);
        }

        [Fact]
        public void ItsRunningClockStartsNoEmission()
        {
            // A rate it never played with stays unused: the clock runs, nothing is emitted.
            var ps = Make();
            var emission = ps.emission; emission.rateOverTime = 20f;
            ps.Emit(new ParticleSystem.EmitParams { startLifetime = 0.05f }, 1);
            for (int step = 0; step < 6; step++)
            {
                ps.Simulate(0.05f, true, false, false);
                if (step > 0) Assert.Equal(0, ps.particleCount);
            }
            Assert.Equal(0.3f, ps.time, 4);
        }

        [Fact]
        public void DeactivateThenReactivate_PlayOnAwakeFalse_NonRestartingSimulateEmitsNothing()
        {
            // Measured in Unity 6000.0.71f1: deactivating an active playOnAwake=false system
            // latches stopped emission, so after re-activation non-restarting Simulate calls
            // advance the stopped clock without firing bursts.
            m_Object = new GameObject("burst-no-awake");
            var ps = m_Object.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = false;
            main.loop = false;
            main.duration = 1f;
            main.startLifetime = 4f;
            main.startSpeed = 1f;
            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = 0f;
            emission.SetBursts(new[]
            {
                new ParticleSystem.Burst(0f, 10),
                new ParticleSystem.Burst(0.10f, 4),
            });
            var shape = ps.shape;
            shape.enabled = false;
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);

            m_Object.SetActive(false);
            m_Object.SetActive(true);

            for (int i = 0; i < 5; i++)
            {
                ps.Simulate(0.016f, false, false, true);
                Assert.Equal(0, ps.particleCount);
                Assert.False(ps.isPlaying);
                Assert.True(ps.isPaused);
            }

            // Control 1 (Unity 6000.0.71f1): Play() after non-restarting Simulate resumes from
            // the advanced clock (0.08s), so the earlier t=0 burst does not fire while the later
            // t=0.10s burst does.
            ps.Play();
            Assert.True(ps.isPlaying);
            Assert.Equal(0.08f, ps.time, 3);
            ps.Simulate(0.05f, false, false, true);
            Assert.Equal(4, ps.particleCount);

            // Control 2 (Unity 6000.0.71f1): Stop() + Play() restarts from t=0 and emits the t=0 burst.
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.Play();
            ps.Simulate(0.05f, false, false, true);
            Assert.Equal(10, ps.particleCount);

            // Control 3: restart=true Simulate after deactivate/reactivate clears stopped emission.
            m_Object.SetActive(false);
            m_Object.SetActive(true);
            ps.Simulate(0.05f, false, true, true);
            Assert.Equal(10, ps.particleCount);
        }

        [Fact]
        public void DeactivateThenReactivate_PlayOnAwakeTrue_StillPlaysAndEmits()
        {
            m_Object = new GameObject("burst-awake");
            var ps = m_Object.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = true;
            main.loop = false;
            main.duration = 1f;
            main.startLifetime = 4f;
            main.startSpeed = 1f;
            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = 0f;
            emission.SetBursts(new[] { new ParticleSystem.Burst(0f, 10) });
            var shape = ps.shape;
            shape.enabled = false;

            m_Object.SetActive(false);
            m_Object.SetActive(true);
            Assert.True(ps.isPlaying);
            ps.Simulate(0.05f, false, false, true);
            Assert.Equal(10, ps.particleCount);
        }

        [Fact]
        public void NeverEnabledInactiveObject_FirstActivate_PlayOnAwakeFalse_NonRestartingSimulateEmits()
        {
            // Control (Unity 6000.0.71f1): a playOnAwake=false system that was never previously
            // active has not been stopped by OnDisable, so non-restarting Simulate starts it.
            var ps = Make();
            var main = ps.main;
            main.loop = false;
            main.duration = 1f;
            main.startLifetime = 4f;
            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = 0f;
            emission.SetBursts(new[] { new ParticleSystem.Burst(0f, 10) });

            for (int i = 0; i < 3; i++)
                ps.Simulate(0.016f, false, false, true);
            Assert.Equal(10, ps.particleCount);
        }
    }
}
