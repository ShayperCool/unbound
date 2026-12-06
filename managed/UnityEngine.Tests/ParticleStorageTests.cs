using Unity.Collections;
using Xunit;

namespace UnityEngine.Tests
{
    // Expectations come from Unity 6000.0.71f1 Editor captures, tests/projects/particleseedaxis
    // storage_*, inherit_* and rotation_emit.
    public class ParticleStorageTests
    {
        static ParticleSystem Make(string name, Transform parent = null)
        {
            var go = new GameObject(name); go.SetActive(false);
            if (parent != null) go.transform.SetParent(parent, false);
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false; ps.randomSeed = 12345;
            var main = ps.main; main.playOnAwake = false; main.loop = false; main.duration = 5;
            main.startLifetime = 2; main.startSpeed = 0; main.startSize = .75f; main.startRotation = .3f;
            var shape = ps.shape; shape.enabled = false;
            var emission = ps.emission; emission.rateOverTime = 0;
            // A Manual sub-emitter emits the child's bursts.
            emission.SetBursts(new[] { new ParticleSystem.Burst(0f, (short)1) });
            go.SetActive(true);
            return ps;
        }

        [Fact]
        public void StorageFollowsTheModulesAtUpdatesAndScriptEmissionOnly()
        {
            var ps = Make("storage");
            try
            {
                var main = ps.main;
                main.startRotation3D = true; main.startSize3D = true;
                // Changing a module does not change the storage until the system updates or emits.
                Assert.False(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
                ps.Emit(1); ps.Clear(false);
                Assert.True(ps.has3DParticleRotations);
                Assert.True(ps.hasNonUniformParticleSizes);
                main.startRotation3D = false; main.startSize3D = false;
                ps.Emit(1); ps.Clear(false);
                Assert.False(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
                // A Simulate call shorter than a fixed step still updates the storage.
                var rotation = ps.rotationOverLifetime; rotation.enabled = true; rotation.separateAxes = true;
                ps.Simulate(.01f, false, true);
                Assert.True(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void ScriptSupplied3DValuesKeepTheStorageUntilAnEmptyRestart()
        {
            var ps = Make("supplied");
            try
            {
                var particle = new ParticleSystem.Particle { startLifetime = 2, remainingLifetime = 2, randomSeed = 7 };
                particle.rotation3D = Vector3.zero;
                ps.SetParticles(new[] { particle }, 1);
                Assert.True(ps.has3DParticleRotations);
                ps.Simulate(.01f, false, false, false);
                Assert.True(ps.has3DParticleRotations);
                ps.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                ps.Play(false);
                ps.Simulate(.01f, false, false, false);
                Assert.False(ps.has3DParticleRotations);
                // Scalar setters do not ask for 3D storage.
                var scalar = new ParticleSystem.Particle { startLifetime = 2, remainingLifetime = 2, rotation = 10, startSize = 2 };
                ps.SetParticles(new[] { scalar }, 1);
                Assert.False(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        static ParticleSystem.Particle Trigger(bool start3D, bool refreshed, bool rotationModule)
        {
            var parent = Make("parent");
            var child = Make("child", parent.transform);
            try
            {
                var pe = parent.emission; pe.enabled = false;
                var main = child.main;
                if (start3D) { main.startRotation3D = true; main.startRotationX = .1f; main.startRotationY = .2f; main.startRotationZ = .3f; }
                if (rotationModule)
                {
                    var r = child.rotationOverLifetime; r.enabled = true; r.separateAxes = true;
                    r.x = .5f; r.y = .6f; r.z = .7f;
                }
                if (refreshed) { child.Emit(1); child.Clear(false); }
                var subs = parent.subEmitters; subs.enabled = true;
                subs.AddSubEmitter(child, ParticleSystemSubEmitterType.Manual, ParticleSystemSubEmitterProperties.InheritRotation);
                var supplied = new ParticleSystem.Particle
                {
                    startLifetime = 4, remainingLifetime = 2, startSize = 2,
                    rotation3D = new Vector3(10f, 20f, 30f), randomSeed = 1,
                };
                parent.TriggerSubEmitter(0, ref supplied);
                var particles = new ParticleSystem.Particle[2];
                Assert.Equal(1, child.GetParticles(particles));
                return particles[0];
            }
            finally { Object.DestroyImmediate(parent.gameObject); }
        }

        [Fact]
        public void InheritedRotationKeepsZUnlessTheChildStartsIn3D()
        {
            // A child that never updated keeps a z rotation only, also with a 3D start rotation.
            var stale = Trigger(start3D: true, refreshed: false, rotationModule: false);
            Assert.Equal(new Vector3(0f, 0f, 47.188736f), stale.rotation3D);
            // Refreshed with a 3D start rotation, it adds the parent's three angles to its own.
            var start3D = Trigger(start3D: true, refreshed: true, rotationModule: false);
            Assert.Equal(15.7295771f, start3D.rotation3D.x, 1e-3f);
            Assert.Equal(31.4591541f, start3D.rotation3D.y, 1e-3f);
            Assert.Equal(47.188736f, start3D.rotation3D.z, 1e-3f);
            // 3D only through its rotation module, it still takes the parent's z alone.
            var module3D = Trigger(start3D: false, refreshed: true, rotationModule: true);
            Assert.Equal(0f, module3D.rotation3D.x, 1e-4f);
            Assert.Equal(0f, module3D.rotation3D.y, 1e-4f);
            Assert.Equal(47.188736f, module3D.rotation3D.z, 1e-3f);
            Assert.Equal(new Vector3(28.64789f, 34.37747f, 40.1070442f), module3D.angularVelocity3D);
            // Without rotation speed storage yet, the module's speed is not kept.
            var staleModule = Trigger(start3D: false, refreshed: false, rotationModule: true);
            Assert.Equal(Vector3.zero, staleModule.angularVelocity3D);
        }

        [Fact]
        public void TriggerSerialsAndThe3DSetterMarksUseSeparateBits()
        {
            Assert.Equal(0u, (ParticleSystem.Particle.FlagRotation3DSet | ParticleSystem.Particle.FlagSize3DSet | ParticleSystem.Particle.FlagHasLight) & ParticleSystem.TriggerSerialMask);
            var ps = Make("serial");
            try
            {
                // A particle read back carrying a trigger serial does not ask for 3D storage.
                var particle = new ParticleSystem.Particle { startLifetime = 2, remainingLifetime = 2 };
                particle.m_Flags = 0x3FFFFFu << 10;
                ps.SetParticles(new[] { particle }, 1);
                Assert.False(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void EmitParamsAsk3DStorageOnlyForTheValuesTheyApply()
        {
            var ps = Make("params");
            try
            {
                var emit = new ParticleSystem.EmitParams { rotation3D = new Vector3(1f, 2f, 3f), startSize3D = new Vector3(1f, 2f, 3f) };
                emit.ResetRotation(); emit.ResetStartSize();
                ps.Emit(emit, 1);
                Assert.False(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
                emit.rotation3D = new Vector3(1f, 2f, 3f);
                ps.Emit(emit, 1);
                Assert.True(ps.has3DParticleRotations);
                Assert.False(ps.hasNonUniformParticleSizes);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void AnEmittedParticleHasItsRotationModuleSpeedAtBirth()
        {
            var ps = Make("emit");
            try
            {
                var r = ps.rotationOverLifetime; r.enabled = true; r.separateAxes = true; r.x = .5f; r.y = .6f; r.z = .7f;
                ps.Emit(1);
                var particles = new ParticleSystem.Particle[2];
                Assert.Equal(1, ps.GetParticles(particles));
                Assert.Equal(new Vector3(28.64789f, 34.37747f, 40.1070442f), particles[0].angularVelocity3D);
            }
            finally { Object.DestroyImmediate(ps.gameObject); }
        }

        [Fact]
        public void AChildWithUniformSizeStorageTakesTheXSizes()
        {
            var parent = Make("parent");
            var child = Make("child", parent.transform);
            try
            {
                var pe = parent.emission; pe.enabled = false;
                var main = child.main; main.startSize3D = true; main.startSizeX = .5f; main.startSizeY = .75f; main.startSizeZ = 1f;
                var subs = parent.subEmitters; subs.enabled = true;
                subs.AddSubEmitter(child, ParticleSystemSubEmitterType.Manual, ParticleSystemSubEmitterProperties.InheritSize);
                var supplied = new ParticleSystem.Particle { startLifetime = 4, remainingLifetime = 2, randomSeed = 1 };
                supplied.startSize3D = new Vector3(2f, 3f, 4f);
                // The parent never updated either: its uniform storage reads the x size.
                Assert.Equal(new Vector3(2f, 2f, 2f), supplied.GetCurrentSize3D(parent));
                parent.TriggerSubEmitter(0, ref supplied);
                var particles = new ParticleSystem.Particle[2];
                Assert.Equal(1, child.GetParticles(particles));
                Assert.Equal(new Vector3(1f, 1f, 1f), particles[0].startSize3D);
            }
            finally { Object.DestroyImmediate(parent.gameObject); }
        }

        [Fact]
        public void GetParticlesPreservesCallerAngularVelocityUntilRotationSpeedStorageIsAllocated()
        {
            var sentinel = new Vector3(11f, 22f, 33f);
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var ps = Make("angvel-measured");
                var buf = new ParticleSystem.Particle[4];
                var nativeBuf = new NativeArray<ParticleSystem.Particle>(4, Allocator.Temp);
                try
                {
                    ps.Emit(1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, ps.GetParticles(buf));
                    Assert.Equal(sentinel, buf[0].angularVelocity3D);

                    var n0 = nativeBuf[0];
                    n0.angularVelocity3D = sentinel;
                    nativeBuf[0] = n0;
                    Assert.Equal(1, ps.GetParticles(nativeBuf));
                    Assert.Equal(sentinel, nativeBuf[0].angularVelocity3D);

                    // Enabling a rotation module and updating allocates rotational-speed storage.
                    var rot = ps.rotationOverLifetime;
                    rot.enabled = true;
                    rot.z = 2f;
                    ps.Simulate(0.02f, false, false, false);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, ps.GetParticles(buf));
                    Assert.Equal(0f, buf[0].angularVelocity3D.x);
                    Assert.Equal(0f, buf[0].angularVelocity3D.y);
                    Assert.Equal(2f * Mathf.Rad2Deg, buf[0].angularVelocity3D.z, 3);

                    // Disabling the rotation module keeps rotational-speed storage allocated.
                    rot.enabled = false;
                    ps.Clear(false);
                    ps.Emit(1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, ps.GetParticles(buf));
                    Assert.Equal(Vector3.zero, buf[0].angularVelocity3D);

                    n0 = nativeBuf[0];
                    n0.angularVelocity3D = sentinel;
                    nativeBuf[0] = n0;
                    Assert.Equal(1, ps.GetParticles(nativeBuf));
                    Assert.Equal(Vector3.zero, nativeBuf[0].angularVelocity3D);
                }
                finally
                {
                    nativeBuf.Dispose();
                    Object.DestroyImmediate(ps.gameObject);
                }

                // Script EmitParams with nonzero angularVelocity allocates rotational-speed storage;
                // zero angularVelocity does not.
                var psEmitZero = Make("angvel-emit-zero");
                var psEmitReset = Make("angvel-emit-reset");
                var psEmitNonZero = Make("angvel-emit-nonzero");
                var psSetZero = Make("angvel-set-zero");
                var psSetNonZero = Make("angvel-set-nonzero");
                var psOldEmitZero = Make("angvel-oldemit-zero");
                var psOldEmitNonZero = Make("angvel-oldemit-nonzero");
                try
                {
                    psEmitZero.Emit(new ParticleSystem.EmitParams { angularVelocity = 0f }, 1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psEmitZero.GetParticles(buf));
                    Assert.Equal(sentinel, buf[0].angularVelocity3D);

                    var resetEp = new ParticleSystem.EmitParams { angularVelocity = 15f };
                    resetEp.ResetAngularVelocity();
                    psEmitReset.Emit(resetEp, 1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psEmitReset.GetParticles(buf));
                    Assert.Equal(sentinel, buf[0].angularVelocity3D);

                    psEmitNonZero.Emit(new ParticleSystem.EmitParams { angularVelocity = 15f }, 1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psEmitNonZero.GetParticles(buf));
                    Assert.Equal(0f, buf[0].angularVelocity3D.x);
                    Assert.Equal(0f, buf[0].angularVelocity3D.y);
                    Assert.Equal(15f, buf[0].angularVelocity3D.z, 4);

                    var zeroPart = new ParticleSystem.Particle { startLifetime = 2f, remainingLifetime = 2f, randomSeed = 1 };
                    psSetZero.SetParticles(new[] { zeroPart }, 1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psSetZero.GetParticles(buf));
                    Assert.Equal(sentinel, buf[0].angularVelocity3D);

                    var spinPart = new ParticleSystem.Particle { startLifetime = 2f, remainingLifetime = 2f, randomSeed = 2, angularVelocity = 25f };
                    psSetNonZero.SetParticles(new[] { spinPart }, 1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psSetNonZero.GetParticles(buf));
                    Assert.Equal(0f, buf[0].angularVelocity3D.x);
                    Assert.Equal(0f, buf[0].angularVelocity3D.y);
                    Assert.Equal(25f, buf[0].angularVelocity3D.z, 4);

                    // 1D rotational-speed storage masks nonzero caller X/Y to zero while exporting Z.
                    buf[0].angularVelocity3D = new Vector3(99f, 88f, 77f);
                    Assert.Equal(1, psSetNonZero.GetParticles(buf));
                    Assert.Equal(0f, buf[0].angularVelocity3D.x);
                    Assert.Equal(0f, buf[0].angularVelocity3D.y);
                    Assert.Equal(25f, buf[0].angularVelocity3D.z, 4);

                    // SetParticles(NativeArray<Particle>) follows the same zero vs nonzero rule.
                    var psSetNativeZero = Make("angvel-set-native-zero");
                    var psSetNativeNonZero = Make("angvel-set-native-nonzero");
                    var psTiny = Make("angvel-tiny");
                    var psOldEmit3D = Make("angvel-oldemit-3d");
                    var psTrigger = Make("angvel-trigger");
                    var setNativeZero = new NativeArray<ParticleSystem.Particle>(1, Allocator.Temp);
                    var setNativeSpin = new NativeArray<ParticleSystem.Particle>(1, Allocator.Temp);
                    try
                    {
                        setNativeZero[0] = zeroPart;
                        psSetNativeZero.SetParticles(setNativeZero, 1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psSetNativeZero.GetParticles(buf));
                        Assert.Equal(sentinel, buf[0].angularVelocity3D);

                        setNativeSpin[0] = spinPart;
                        psSetNativeNonZero.SetParticles(setNativeSpin, 1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psSetNativeNonZero.GetParticles(buf));
                        Assert.Equal(0f, buf[0].angularVelocity3D.x);
                        Assert.Equal(0f, buf[0].angularVelocity3D.y);
                        Assert.Equal(25f, buf[0].angularVelocity3D.z, 4);

                        // Sub-1e-19f nonzero angularVelocity must not underflow sqrMagnitude.
                        var tinyPart = new ParticleSystem.Particle { startLifetime = 2f, remainingLifetime = 2f, randomSeed = 3, angularVelocity = 1e-25f };
                        psTiny.SetParticles(new[] { tinyPart }, 1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psTiny.GetParticles(buf));
                        Assert.Equal(0f, buf[0].angularVelocity3D.x);
                        Assert.Equal(0f, buf[0].angularVelocity3D.y);
                        Assert.NotEqual(sentinel.z, buf[0].angularVelocity3D.z);

#pragma warning disable CS0618
                        // Deprecated Emit(Particle) with 3D angularVelocity3D preserves all 3 components.
                        var spin3D = new ParticleSystem.Particle
                        {
                            startLifetime = 2f,
                            remainingLifetime = 2f,
                            randomSeed = 4,
                            angularVelocity3D = new Vector3(10f, 20f, 30f),
                        };
                        psOldEmit3D.Emit(spin3D);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psOldEmit3D.GetParticles(buf));
                        Assert.Equal(10f, buf[0].angularVelocity3D.x, 4);
                        Assert.Equal(20f, buf[0].angularVelocity3D.y, 4);
                        Assert.Equal(30f, buf[0].angularVelocity3D.z, 4);
#pragma warning restore CS0618

                        // WriteParticlesAt (SetTriggerParticles write-back): zero angularVelocity leaves
                        // rotational-speed storage unallocated; nonzero exposes written angularVelocity.
                        psTrigger.Emit(1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psTrigger.GetParticles(buf));
                        Assert.Equal(sentinel, buf[0].angularVelocity3D);
                        var trigZero = buf[0];
                        trigZero.angularVelocity3D = Vector3.zero;
                        trigZero.startColor = new Color32(10, 20, 30, 255);
                        psTrigger.WriteParticlesAt(new[] { 0 }, new[] { trigZero }, 1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psTrigger.GetParticles(buf));
                        Assert.Equal(sentinel, buf[0].angularVelocity3D);
                        var trigWritten = buf[0];
                        trigWritten.angularVelocity3D = new Vector3(5f, 6f, 7f);
                        psTrigger.WriteParticlesAt(new[] { 0 }, new[] { trigWritten }, 1);
                        buf[0].angularVelocity3D = sentinel;
                        Assert.Equal(1, psTrigger.GetParticles(buf));
                        Assert.Equal(5f, buf[0].angularVelocity3D.x, 4);
                        Assert.Equal(6f, buf[0].angularVelocity3D.y, 4);
                        Assert.Equal(7f, buf[0].angularVelocity3D.z, 4);
                    }
                    finally
                    {
                        setNativeZero.Dispose();
                        setNativeSpin.Dispose();
                        Object.DestroyImmediate(psSetNativeZero.gameObject);
                        Object.DestroyImmediate(psSetNativeNonZero.gameObject);
                        Object.DestroyImmediate(psTiny.gameObject);
                        Object.DestroyImmediate(psOldEmit3D.gameObject);
                        Object.DestroyImmediate(psTrigger.gameObject);
                    }

#pragma warning disable CS0618
                    psOldEmitZero.Emit(zeroPart);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psOldEmitZero.GetParticles(buf));
                    Assert.Equal(sentinel, buf[0].angularVelocity3D);

                    psOldEmitNonZero.Emit(spinPart);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, psOldEmitNonZero.GetParticles(buf));
                    Assert.Equal(0f, buf[0].angularVelocity3D.x);
                    Assert.Equal(0f, buf[0].angularVelocity3D.y);
                    Assert.Equal(25f, buf[0].angularVelocity3D.z, 4);
#pragma warning restore CS0618
                }
                finally
                {
                    Object.DestroyImmediate(psEmitZero.gameObject);
                    Object.DestroyImmediate(psEmitReset.gameObject);
                    Object.DestroyImmediate(psEmitNonZero.gameObject);
                    Object.DestroyImmediate(psSetZero.gameObject);
                    Object.DestroyImmediate(psSetNonZero.gameObject);
                    Object.DestroyImmediate(psOldEmitZero.gameObject);
                    Object.DestroyImmediate(psOldEmitNonZero.gameObject);
                }
            }

            // Unmeasured release families retain the legacy zero-overwrite behavior.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var ps = Make("angvel-unmeasured");
                var buf = new ParticleSystem.Particle[2];
                try
                {
                    ps.Emit(1);
                    buf[0].angularVelocity3D = sentinel;
                    Assert.Equal(1, ps.GetParticles(buf));
                    Assert.Equal(Vector3.zero, buf[0].angularVelocity3D);
                }
                finally { Object.DestroyImmediate(ps.gameObject); }
            }
        }
    }

    /// <summary>A parent's event emission in a frame update takes the child's storage as its
    /// modules ask, unlike a script's TriggerSubEmitter.</summary>
    [Collection("Particle culling frames")]
    public sealed class ParticleStorageFrameTests : System.IDisposable
    {
        readonly float m_DeltaTime = Time.s_DeltaTime;
        readonly float m_UnscaledDeltaTime = Time.s_UnscaledDeltaTime;
        readonly bool m_InFixedTimeStep = Time.s_InFixedTimeStep;
        readonly float m_MaximumParticleDeltaTime = Time.s_MaximumParticleDeltaTime;

        public ParticleStorageFrameTests()
        {
            Time.s_DeltaTime = .02f;
            Time.s_UnscaledDeltaTime = .02f;
            Time.s_InFixedTimeStep = false;
            Time.s_MaximumParticleDeltaTime = .03f;
        }

        public void Dispose()
        {
            Time.s_DeltaTime = m_DeltaTime;
            Time.s_UnscaledDeltaTime = m_UnscaledDeltaTime;
            Time.s_InFixedTimeStep = m_InFixedTimeStep;
            Time.s_MaximumParticleDeltaTime = m_MaximumParticleDeltaTime;
        }

        [Fact]
        public void ADeathChildKeepsItsOwn3DStartRotation()
        {
            var parentGo = new GameObject("parent"); parentGo.SetActive(false);
            var parent = parentGo.AddComponent<ParticleSystem>();
            var childGo = new GameObject("child"); childGo.SetActive(false);
            childGo.transform.SetParent(parentGo.transform, false);
            var child = childGo.AddComponent<ParticleSystem>();
            try
            {
                foreach (var ps in new[] { parent, child })
                {
                    var main = ps.main; main.playOnAwake = false; main.startSpeed = 0; main.startLifetime = .05f;
                    var shape = ps.shape; shape.enabled = false;
                    var emission = ps.emission; emission.rateOverTime = 0;
                    emission.SetBursts(new[] { new ParticleSystem.Burst(0f, (short)1) });
                }
                var childMain = child.main; childMain.startLifetime = 5;
                var subs = parent.subEmitters; subs.enabled = true;
                subs.AddSubEmitter(child, ParticleSystemSubEmitterType.Death, ParticleSystemSubEmitterProperties.InheritNothing);
                parentGo.SetActive(true); childGo.SetActive(true);
                childMain.startRotation3D = true; childMain.startRotationX = .1f; childMain.startRotationY = .2f; childMain.startRotationZ = .3f;
                parent.Play(false);
                for (int i = 0; i < 6 && child.particleCount == 0; i++)
                {
                    Unbound.Runtime.ParticleSystemManager.UpdateAll();
                    Unbound.Runtime.ParticleSystemManager.CompleteUpdate();
                    Time.s_FrameCount++;
                }
                var particles = new ParticleSystem.Particle[4];
                Assert.Equal(1, child.GetParticles(particles));
                Assert.Equal(5.729578f, particles[0].rotation3D.x, 1e-3f);
                Assert.Equal(11.459156f, particles[0].rotation3D.y, 1e-3f);
            }
            finally { Object.DestroyImmediate(parentGo); }
        }
    }
}
