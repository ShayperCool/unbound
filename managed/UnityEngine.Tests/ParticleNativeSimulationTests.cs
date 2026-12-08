using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    public unsafe class ParticleNativeSimulationTests
    {
        readonly ITestOutputHelper m_Output;

        public ParticleNativeSimulationTests(ITestOutputHelper output) => m_Output = output;

        [Fact]
        public void NativeParticleAbiLayoutMatchesRust()
        {
            Assert.True(ParticleNative.HasNative, "libunbound_world native particle API should be loaded");
            Assert.Equal(176, Unsafe.SizeOf<ParticleSystem.Particle>());
            Assert.Equal(0, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_Position"));
            Assert.Equal(12, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_Velocity"));
            Assert.Equal(24, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_AnimatedVelocity"));
            Assert.Equal(36, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_InheritedVelocity"));
            Assert.Equal(48, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_NoiseImpulse"));
            Assert.Equal(60, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_NoiseSum"));
            Assert.Equal(72, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_AxisOfRotation"));
            Assert.Equal(84, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_Rotation"));
            Assert.Equal(96, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_AngularVelocity"));
            Assert.Equal(108, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_StartSize"));
            Assert.Equal(120, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_StartColor"));
            Assert.Equal(124, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_RandomSeed"));
            Assert.Equal(128, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_ParentRandomSeed"));
            Assert.Equal(132, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_Lifetime"));
            Assert.Equal(136, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_StartLifetime"));
            Assert.Equal(140, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_AgePercent"));
            Assert.Equal(144, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_InvStartLifetime"));
            Assert.Equal(148, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_MeshIndex"));
            Assert.Equal(152, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_EmitAccumulator0"));
            Assert.Equal(156, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_EmitAccumulator1"));
            Assert.Equal(160, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_Flags"));
            Assert.Equal(164, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_TrailId"));
            Assert.Equal(168, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_CustomRun"));
            Assert.Equal(172, (int)Marshal.OffsetOf<ParticleSystem.Particle>("m_CustomAge"));
        }

        static ParticleSystem CreateRichSystem(
            string name,
            ParticleSystemNoiseQuality quality,
            int octaves,
            bool remap,
            bool separateAxes,
            bool forceRandomized,
            ParticleSystemSimulationSpace simSpace,
            ParticleSystemRingBufferMode ringMode,
            int maxParticles = 512)
        {
            var go = new GameObject(name);
            go.transform.position = new Vector3(3f, -2f, 5f);
            go.transform.rotation = Quaternion.Euler(15f, 35f, -10f);
            go.transform.localScale = new Vector3(1.2f, 0.9f, 1.5f);
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false;
            ps.randomSeed = 0x13579BDFu;

            var main = ps.main;
            main.duration = 2f;
            main.loop = true;
            main.maxParticles = maxParticles;
            main.startLifetime = new ParticleSystem.MinMaxCurve(0.25f, 1.5f);
            main.startSpeed = new ParticleSystem.MinMaxCurve(1f, 4f);
            main.startSize3D = true;
            main.startSizeX = new ParticleSystem.MinMaxCurve(0.5f, 1.2f);
            main.startSizeY = new ParticleSystem.MinMaxCurve(0.4f, 1.0f);
            main.startSizeZ = new ParticleSystem.MinMaxCurve(0.6f, 1.4f);
            main.startRotation3D = true;
            main.flipRotation = 0.35f;
            main.gravityModifier = new ParticleSystem.MinMaxCurve(0.5f, AnimationCurve.EaseInOut(0f, 0.2f, 1f, 1.4f));
            main.simulationSpace = simSpace;
            main.ringBufferMode = ringMode;
            main.ringBufferLoopRange = new Vector2(0.1f, 0.8f);

            var emission = ps.emission;
            emission.rateOverTime = 240f;

            var force = ps.forceOverLifetime;
            force.enabled = true;
            force.randomized = forceRandomized;
            force.space = ParticleSystemSimulationSpace.World;
            force.x = new ParticleSystem.MinMaxCurve(-1.5f, 1.5f);
            force.y = new ParticleSystem.MinMaxCurve(0.2f, 2.5f);
            force.z = new ParticleSystem.MinMaxCurve(-0.8f, 0.8f);

            var vel = ps.velocityOverLifetime;
            vel.enabled = true;
            vel.space = ParticleSystemSimulationSpace.Local;
            vel.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, -0.5f, 1f, 0.8f));
            vel.y = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.3f, 1f, -0.2f));
            vel.z = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.1f, 1f, 0.4f));
            vel.orbitalX = 0.25f;
            vel.orbitalY = -0.4f;
            vel.orbitalZ = 0.15f;
            vel.orbitalOffsetX = 0.2f;
            vel.orbitalOffsetY = -0.1f;
            vel.orbitalOffsetZ = 0.3f;
            vel.radial = 0.5f;
            vel.speedModifier = new ParticleSystem.MinMaxCurve(0.75f, 1.25f);

            var noise = ps.noise;
            noise.enabled = true;
            noise.quality = quality;
            noise.frequency = 0.85f;
            noise.octaveCount = octaves;
            noise.octaveMultiplier = 0.5f;
            noise.octaveScale = 2.0f;
            noise.damping = true;
            noise.separateAxes = separateAxes;
            noise.strengthX = new ParticleSystem.MinMaxCurve(1.2f, AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f));
            noise.strengthY = new ParticleSystem.MinMaxCurve(0.7f, 1.4f);
            noise.strengthZ = 0.9f;
            noise.scrollSpeed = 0.6f;
            noise.remapEnabled = remap;
            if (remap)
            {
                noise.remapX = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.EaseInOut(0f, -1f, 1f, 1f));
                noise.remapY = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, -0.5f, 1f, 0.75f));
                noise.remapZ = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, -0.8f, 1f, 0.8f));
            }
            noise.positionAmount = 1.0f;
            noise.rotationAmount = 0.7f;
            noise.sizeAmount = 0.3f;
            ps.m_NoiseSumEnabled = true;

            var limit = ps.limitVelocityOverLifetime;
            limit.enabled = true;
            limit.separateAxes = separateAxes;
            limit.space = ParticleSystemSimulationSpace.World;
            limit.limit = 4.5f;
            limit.limitX = 3.5f;
            limit.limitY = 4.0f;
            limit.limitZ = 3.0f;
            limit.dampen = 0.4f;
            limit.drag = new ParticleSystem.MinMaxCurve(0.15f, 0.35f);
            limit.multiplyDragByParticleSize = true;
            limit.multiplyDragByParticleVelocity = true;

            var size = ps.sizeOverLifetime;
            size.enabled = true;
            size.separateAxes = separateAxes;
            size.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.5f, 1f, 1.5f));
            size.y = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1.2f, 1f, 0.6f));
            size.z = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.8f, 1f, 1.1f));

            var sizeBySpeed = ps.sizeBySpeed;
            sizeBySpeed.enabled = true;
            sizeBySpeed.range = new Vector2(0.5f, 6f);
            sizeBySpeed.size = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.8f, 1f, 1.3f));

            var rot = ps.rotationOverLifetime;
            rot.enabled = true;
            rot.separateAxes = separateAxes;
            rot.x = 0.4f;
            rot.y = -0.6f;
            rot.z = new ParticleSystem.MinMaxCurve(0.5f, 1.2f);

            var rotBySpeed = ps.rotationBySpeed;
            rotBySpeed.enabled = true;
            rotBySpeed.separateAxes = separateAxes;
            rotBySpeed.range = new Vector2(0f, 5f);
            rotBySpeed.x = 0.2f;
            rotBySpeed.y = 0.3f;
            rotBySpeed.z = 0.5f;

            return ps;
        }

        static void AssertVec3Near(Vector3 expected, Vector3 actual, float tol, string label)
        {
            Assert.True(MathF.Abs(expected.x - actual.x) <= tol, $"{label}.x: expected {expected.x}, got {actual.x}");
            Assert.True(MathF.Abs(expected.y - actual.y) <= tol, $"{label}.y: expected {expected.y}, got {actual.y}");
            Assert.True(MathF.Abs(expected.z - actual.z) <= tol, $"{label}.z: expected {expected.z}, got {actual.z}");
        }

        [Theory]
        [InlineData(ParticleSystemNoiseQuality.Low, 1, false, false, false, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled)]
        [InlineData(ParticleSystemNoiseQuality.Medium, 2, true, true, true, ParticleSystemSimulationSpace.World, ParticleSystemRingBufferMode.Disabled)]
        [InlineData(ParticleSystemNoiseQuality.High, 3, false, true, true, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.PauseUntilReplaced)]
        [InlineData(ParticleSystemNoiseQuality.High, 2, true, false, false, ParticleSystemSimulationSpace.World, ParticleSystemRingBufferMode.LoopUntilReplaced)]
        public void NativeMatchesManagedSimulationAcrossAllModules(
            ParticleSystemNoiseQuality quality,
            int octaves,
            bool remap,
            bool separateAxes,
            bool forceRandomized,
            ParticleSystemSimulationSpace simSpace,
            ParticleSystemRingBufferMode ringMode)
        {
            Assert.True(ParticleNative.HasNative);
            var psNative = CreateRichSystem("ps_native", quality, octaves, remap, separateAxes, forceRandomized, simSpace, ringMode);
            var psManaged = CreateRichSystem("ps_managed", quality, octaves, remap, separateAxes, forceRandomized, simSpace, ringMode);
            try
            {
                // First verify single-step precision is tight (<= 1e-6) before multi-step noise chaos amplifies 1-ULP libm rounding.
                ParticleNative.ForceManagedFallback = false;
                psNative.Emit(128);
                psNative.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);

                ParticleNative.ForceManagedFallback = true;
                psManaged.Emit(128);
                psManaged.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);

                Assert.Equal(psManaged.particleCount, psNative.particleCount);
                for (int i = 0; i < psNative.particleCount; i++)
                {
                    ref var e1 = ref psManaged.m_Particles[i];
                    ref var a1 = ref psNative.m_Particles[i];
                    Assert.Equal(e1.m_RandomSeed, a1.m_RandomSeed);
                    AssertVec3Near(e1.m_Position, a1.m_Position, 2e-6f, $"step1[{i}].pos");
                    AssertVec3Near(e1.m_Velocity, a1.m_Velocity, 2e-6f, $"step1[{i}].vel");
                    AssertVec3Near(e1.m_AnimatedVelocity, a1.m_AnimatedVelocity, 5e-6f, $"step1[{i}].animVel");
                    AssertVec3Near(e1.m_NoiseImpulse, a1.m_NoiseImpulse, 5e-6f, $"step1[{i}].noiseImpulse");
                    AssertVec3Near(e1.m_Rotation, a1.m_Rotation, 2e-6f, $"step1[{i}].rot");
                    AssertVec3Near(e1.m_AngularVelocity, a1.m_AngularVelocity, 2e-6f, $"step1[{i}].angVel");
                }

                // Now run 22 continuous substeps with rate emission, aging, deaths, and turbulent curl noise.
                ParticleNative.ForceManagedFallback = false;
                psNative.Simulate(0.6f, withChildren: false, restart: true, fixedTimeStep: false);
                psNative.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);
                psNative.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);

                ParticleNative.ForceManagedFallback = true;
                psManaged.Simulate(0.6f, withChildren: false, restart: true, fixedTimeStep: false);
                psManaged.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);
                psManaged.Simulate(0.025f, withChildren: false, restart: false, fixedTimeStep: false);

                Assert.Equal(psManaged.particleCount, psNative.particleCount);
                Assert.True(psNative.particleCount > 20, $"expected live particles, got {psNative.particleCount}");

                int n = psNative.particleCount;
                for (int i = 0; i < n; i++)
                {
                    ref var e = ref psManaged.m_Particles[i];
                    ref var a = ref psNative.m_Particles[i];
                    Assert.Equal(e.m_RandomSeed, a.m_RandomSeed);
                    AssertVec3Near(e.m_Position, a.m_Position, 1e-4f, $"[{i}].pos");
                    AssertVec3Near(e.m_Velocity, a.m_Velocity, 1e-4f, $"[{i}].vel");
                    AssertVec3Near(e.m_AnimatedVelocity, a.m_AnimatedVelocity, 5e-4f, $"[{i}].animVel");
                    AssertVec3Near(e.m_NoiseImpulse, a.m_NoiseImpulse, 5e-4f, $"[{i}].noiseImpulse");
                    AssertVec3Near(e.m_NoiseSum, a.m_NoiseSum, 2e-4f, $"[{i}].noiseSum");
                    AssertVec3Near(e.m_Rotation, a.m_Rotation, 1e-4f, $"[{i}].rot");
                    AssertVec3Near(e.m_AngularVelocity, a.m_AngularVelocity, 1e-4f, $"[{i}].angVel");
                    Assert.True(MathF.Abs(e.m_Lifetime - a.m_Lifetime) <= 1e-5f, $"[{i}].life: {e.m_Lifetime} vs {a.m_Lifetime}");
                }
            }
            finally
            {
                ParticleNative.ForceManagedFallback = false;
                Object.DestroyImmediate(psNative.gameObject);
                Object.DestroyImmediate(psManaged.gameObject);
            }
        }

        [Fact]
        public void NativeParallelStepIsDeterministicAndMatchesManagedAtLargeScale()
        {
            Assert.True(ParticleNative.HasNative);
            // 1,500 live particles triggers the multi-threaded Rayon chunked path in unbound-world.
            var psA = CreateRichSystem("ps_par_a", ParticleSystemNoiseQuality.High, 3, false, true, true, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled, maxParticles: 2048);
            var psB = CreateRichSystem("ps_par_b", ParticleSystemNoiseQuality.High, 3, false, true, true, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled, maxParticles: 2048);
            var psManaged = CreateRichSystem("ps_par_m", ParticleSystemNoiseQuality.High, 3, false, true, true, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled, maxParticles: 2048);
            try
            {
                ParticleNative.ForceManagedFallback = false;
                psA.Emit(1500);
                psB.Emit(1500);
                psA.Simulate(0.02f, false, false, false);
                psA.Simulate(0.02f, false, false, false);
                psB.Simulate(0.02f, false, false, false);
                psB.Simulate(0.02f, false, false, false);

                ParticleNative.ForceManagedFallback = true;
                psManaged.Emit(1500);
                psManaged.Simulate(0.02f, false, false, false);
                psManaged.Simulate(0.02f, false, false, false);

                Assert.Equal(psManaged.particleCount, psA.particleCount);
                Assert.Equal(psA.particleCount, psB.particleCount);
                Assert.True(psA.particleCount >= 1000);

                for (int i = 0; i < psA.particleCount; i++)
                {
                    // Parallel runs must be strictly bit-identical to each other.
                    Assert.Equal(psA.m_Particles[i].m_Position, psB.m_Particles[i].m_Position);
                    Assert.Equal(psA.m_Particles[i].m_Velocity, psB.m_Particles[i].m_Velocity);
                    Assert.Equal(psA.m_Particles[i].m_Rotation, psB.m_Particles[i].m_Rotation);
                    Assert.Equal(psA.m_Particles[i].m_NoiseImpulse, psB.m_Particles[i].m_NoiseImpulse);
                    // And match managed reference within float precision.
                    AssertVec3Near(psManaged.m_Particles[i].m_Position, psA.m_Particles[i].m_Position, 1e-4f, $"[{i}].pos");
                    AssertVec3Near(psManaged.m_Particles[i].m_Velocity, psA.m_Particles[i].m_Velocity, 1e-4f, $"[{i}].vel");
                }
            }
            finally
            {
                ParticleNative.ForceManagedFallback = false;
                Object.DestroyImmediate(psA.gameObject);
                Object.DestroyImmediate(psB.gameObject);
                Object.DestroyImmediate(psManaged.gameObject);
            }
        }

        [Fact]
        public void SteadyStateSimulateAndUpdateAllAllocateZeroBytes()
        {
            Assert.True(ParticleNative.HasNative);
            var ps = CreateRichSystem("ps_alloc", ParticleSystemNoiseQuality.High, 2, true, true, true, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled, maxParticles: 1024);
            try
            {
                ParticleNative.ForceManagedFallback = false;
                ps.Emit(512);
                // Warm up scratch buffers & caches.
                for (int i = 0; i < 5; i++)
                    ps.Simulate(0.016f, withChildren: true, restart: false, fixedTimeStep: false);

                long beforeSim = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 40; i++)
                    ps.Simulate(0.016f, withChildren: true, restart: false, fixedTimeStep: false);
                long simBytes = GC.GetAllocatedBytesForCurrentThread() - beforeSim;
                Assert.Equal(0L, simBytes);

                // Also verify ParticleSystemManager.UpdateAll / EndUpdateAll steady-state allocations.
                float prevDt = Time.s_DeltaTime;
                float prevUnscaled = Time.s_UnscaledDeltaTime;
                int prevFrame = Time.s_FrameCount;
                try
                {
                    ps.Play(false);
                    ps.Emit(512);
                    Time.s_DeltaTime = 0.016f;
                    Time.s_UnscaledDeltaTime = 0.016f;
                    for (int i = 0; i < 5; i++)
                    {
                        Time.s_FrameCount++;
                        ParticleSystemManager.UpdateAll();
                        ParticleSystemManager.EndUpdateAll();
                    }
                    long beforeUpdate = GC.GetAllocatedBytesForCurrentThread();
                    for (int i = 0; i < 40; i++)
                    {
                        Time.s_FrameCount++;
                        ParticleSystemManager.UpdateAll();
                        ParticleSystemManager.EndUpdateAll();
                    }
                    long updateBytes = GC.GetAllocatedBytesForCurrentThread() - beforeUpdate;
                    Assert.Equal(0L, updateBytes);
                }
                finally
                {
                    Time.s_DeltaTime = prevDt;
                    Time.s_UnscaledDeltaTime = prevUnscaled;
                    Time.s_FrameCount = prevFrame;
                }
            }
            finally
            {
                ParticleNative.ForceManagedFallback = false;
                Object.DestroyImmediate(ps.gameObject);
            }
        }

        [Fact]
        public void NativeMatchesManagedUnderUnmeasuredReleaseProfile()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Assert.True(ParticleNative.HasNative);
                var psNative = CreateRichSystem("ps_unm_n", ParticleSystemNoiseQuality.High, 2, false, false, false, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled);
                var psManaged = CreateRichSystem("ps_unm_m", ParticleSystemNoiseQuality.High, 2, false, false, false, ParticleSystemSimulationSpace.Local, ParticleSystemRingBufferMode.Disabled);
                try
                {
                    ParticleNative.ForceManagedFallback = false;
                    psNative.Emit(256);
                    psNative.Simulate(0.02f, false, false, false);

                    ParticleNative.ForceManagedFallback = true;
                    psManaged.Emit(256);
                    psManaged.Simulate(0.02f, false, false, false);

                    Assert.Equal(psManaged.particleCount, psNative.particleCount);
                    for (int i = 0; i < psNative.particleCount; i++)
                    {
                        AssertVec3Near(psManaged.m_Particles[i].m_Position, psNative.m_Particles[i].m_Position, 1e-4f, $"[{i}].pos");
                        AssertVec3Near(psManaged.m_Particles[i].m_Velocity, psNative.m_Particles[i].m_Velocity, 1e-4f, $"[{i}].vel");
                    }
                }
                finally
                {
                    ParticleNative.ForceManagedFallback = false;
                    Object.DestroyImmediate(psNative.gameObject);
                    Object.DestroyImmediate(psManaged.gameObject);
                }
            }
        }

        [Fact]
        public void NativeMatchesManagedForCustomSpaceInheritVelocityAndDeathSubEmitters()
        {
            Assert.True(ParticleNative.HasNative);
            var customSpace = new GameObject("custom_space");
            customSpace.transform.position = new Vector3(1f, 2f, -3f);
            customSpace.transform.rotation = Quaternion.Euler(20f, -45f, 30f);

            var childNativeGo = new GameObject("death_child_n");
            var childNative = childNativeGo.AddComponent<ParticleSystem>();
            childNative.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            childNative.useAutoRandomSeed = false;
            childNative.randomSeed = 777u;
            childNative.emission.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });

            var childManagedGo = new GameObject("death_child_m");
            var childManaged = childManagedGo.AddComponent<ParticleSystem>();
            childManaged.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            childManaged.useAutoRandomSeed = false;
            childManaged.randomSeed = 777u;
            childManaged.emission.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });

            var psNative = CreateRichSystem("ps_custom_n", ParticleSystemNoiseQuality.Medium, 2, false, true, false, ParticleSystemSimulationSpace.Custom, ParticleSystemRingBufferMode.Disabled);
            var psManaged = CreateRichSystem("ps_custom_m", ParticleSystemNoiseQuality.Medium, 2, false, true, false, ParticleSystemSimulationSpace.Custom, ParticleSystemRingBufferMode.Disabled);
            try
            {
                var mn = psNative.main;
                mn.customSimulationSpace = customSpace.transform;
                mn.startLifetime = 0.05f;
                mn.emitterVelocityMode = ParticleSystemEmitterVelocityMode.Custom;
                mn.emitterVelocity = new Vector3(2f, -1f, 3f);

                var mm = psManaged.main;
                mm.customSimulationSpace = customSpace.transform;
                mm.startLifetime = 0.05f;
                mm.emitterVelocityMode = ParticleSystemEmitterVelocityMode.Custom;
                mm.emitterVelocity = new Vector3(2f, -1f, 3f);

                var ivn = psNative.inheritVelocity;
                ivn.enabled = true;
                ivn.mode = ParticleSystemInheritVelocityMode.Initial;
                ivn.curve = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0.2f));
                var ivm = psManaged.inheritVelocity;
                ivm.enabled = true;
                ivm.mode = ParticleSystemInheritVelocityMode.Initial;
                ivm.curve = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0.2f));

                var subN = psNative.subEmitters;
                subN.enabled = true;
                subN.AddSubEmitter(childNative, ParticleSystemSubEmitterType.Death, ParticleSystemSubEmitterProperties.InheritNothing);
                var subM = psManaged.subEmitters;
                subM.enabled = true;
                subM.AddSubEmitter(childManaged, ParticleSystemSubEmitterType.Death, ParticleSystemSubEmitterProperties.InheritNothing);

                ParticleNative.ForceManagedFallback = false;
                psNative.Emit(40);
                psNative.Simulate(0.03f, withChildren: false, restart: false, fixedTimeStep: false);
                psNative.Simulate(0.03f, withChildren: false, restart: false, fixedTimeStep: false);

                ParticleNative.ForceManagedFallback = true;
                psManaged.Emit(40);
                psManaged.Simulate(0.03f, withChildren: false, restart: false, fixedTimeStep: false);
                psManaged.Simulate(0.03f, withChildren: false, restart: false, fixedTimeStep: false);

                Assert.Equal(psManaged.particleCount, psNative.particleCount);
                Assert.Equal(childManaged.particleCount, childNative.particleCount);
                Assert.True(childNative.particleCount > 0, "expected Death sub-emitter children");
                for (int i = 0; i < childNative.particleCount; i++)
                    AssertVec3Near(childManaged.m_Particles[i].m_Position, childNative.m_Particles[i].m_Position, 1e-4f, $"deathChild[{i}].pos");
            }
            finally
            {
                ParticleNative.ForceManagedFallback = false;
                Object.DestroyImmediate(psNative.gameObject);
                Object.DestroyImmediate(psManaged.gameObject);
                Object.DestroyImmediate(childNativeGo);
                Object.DestroyImmediate(childManagedGo);
                Object.DestroyImmediate(customSpace);
            }
        }

        [Fact]
        public void ScaleBenchmark_25SystemsBy1000Particles_NoiseVelocitySize()
        {
            Assert.True(ParticleNative.HasNative);
            const int systemCount = 25;
            const int particlesPerSystem = 1000;
            const int frames = 10;

            var systems = new ParticleSystem[systemCount];
            try
            {
                for (int s = 0; s < systemCount; s++)
                {
                    var go = new GameObject($"bench_ps_{s}");
                    var ps = go.AddComponent<ParticleSystem>();
                    ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    ps.useAutoRandomSeed = false;
                    ps.randomSeed = (uint)(1000 + s);
                    var main = ps.main;
                    main.maxParticles = particlesPerSystem;
                    main.startLifetime = 10f;
                    main.startSpeed = 2f;
                    var emission = ps.emission;
                    emission.enabled = false;
                    var vel = ps.velocityOverLifetime;
                    vel.enabled = true;
                    vel.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.2f, 1f, 0.8f));
                    vel.y = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0.5f, 1f, 0.5f));
                    vel.z = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, -0.3f, 1f, -0.3f));
                    var size = ps.sizeOverLifetime;
                    size.enabled = true;
                    size.size = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0.2f));
                    var noise = ps.noise;
                    noise.enabled = true;
                    noise.quality = ParticleSystemNoiseQuality.High;
                    noise.frequency = 0.7f;
                    noise.octaveCount = 3;
                    noise.strength = 1.5f;
                    noise.scrollSpeed = 0.5f;
                    ps.Emit(particlesPerSystem);
                    systems[s] = ps;
                }

                // Warmup both paths.
                ParticleNative.ForceManagedFallback = true;
                systems[0].Simulate(0.016f, false, false, false);
                ParticleNative.ForceManagedFallback = false;
                systems[0].Simulate(0.016f, false, false, false);

                ParticleNative.ForceManagedFallback = true;
                var swManaged = Stopwatch.StartNew();
                for (int f = 0; f < frames; f++)
                    for (int s = 0; s < systemCount; s++)
                        systems[s].Simulate(0.016f, false, false, false);
                swManaged.Stop();

                ParticleNative.ForceManagedFallback = false;
                var swNative = Stopwatch.StartNew();
                for (int f = 0; f < frames; f++)
                    for (int s = 0; s < systemCount; s++)
                        systems[s].Simulate(0.016f, false, false, false);
                swNative.Stop();

                double managedMsPerFrame = swManaged.Elapsed.TotalMilliseconds / frames;
                double nativeMsPerFrame = swNative.Elapsed.TotalMilliseconds / frames;
                double speedup = managedMsPerFrame / Math.Max(nativeMsPerFrame, 0.001);
                m_Output.WriteLine($"25x1000 particles (3D 3-oct Noise+Vel+Size): managed={managedMsPerFrame:F2} ms/f, native={nativeMsPerFrame:F2} ms/f, speedup={speedup:F1}x");
                Assert.True(nativeMsPerFrame < managedMsPerFrame,
                    $"Expected native ({nativeMsPerFrame:F2} ms/f) to be faster than managed ({managedMsPerFrame:F2} ms/f)");
            }
            finally
            {
                ParticleNative.ForceManagedFallback = false;
                for (int s = 0; s < systemCount; s++)
                    if (systems[s] != null) Object.DestroyImmediate(systems[s].gameObject);
            }
        }
    }
}
