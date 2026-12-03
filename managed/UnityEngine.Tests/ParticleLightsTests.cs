using System;
using System.Collections.Generic;
using System.Linq;
using UnityEngine.ParticleSystemJobs;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Unit tests for <see cref="ParticleSystem.LightsModule"/> matching Unity 6000.0.71f1
    /// (<c>tests/projects/particlelights</c>).</summary>
    [Collection("Frames")]
    public sealed class ParticleLightsTests
    {
        static int Hits(string member) =>
            Unbound.Runtime.Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        static (ParticleSystem ps, Light template, List<Object> cleanup) Make(
            LightType type = LightType.Point,
            Color? templateColor = null,
            float intensity = 2f,
            float range = 3f,
            bool templateEnabled = true,
            bool templateActive = true)
        {
            var cleanup = new List<Object>();
            var tplGo = new GameObject("TplLight");
            cleanup.Add(tplGo);
            var tpl = tplGo.AddComponent<Light>();
            tpl.type = type;
            tpl.color = templateColor ?? Color.white;
            tpl.intensity = intensity;
            tpl.range = range;
            tpl.enabled = templateEnabled;
            tplGo.SetActive(templateActive);

            var psGo = new GameObject("PsLights");
            cleanup.Add(psGo);
            var ps = psGo.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false;
            ps.randomSeed = 42u;
            var main = ps.main;
            main.loop = false;
            main.playOnAwake = false;
            main.duration = 10f;
            main.startLifetime = 10f;
            main.startSpeed = 0f;
            main.startSize = 1f;
            main.startColor = Color.white;
            main.simulationSpace = ParticleSystemSimulationSpace.World;
            var em = ps.emission;
            em.enabled = false;
            var sh = ps.shape;
            sh.enabled = false;
            var lm = ps.lights;
            lm.enabled = true;
            lm.light = tpl;
            lm.ratio = 1f;
            lm.useRandomDistribution = false;
            lm.useParticleColor = true;
            lm.sizeAffectsRange = false;
            lm.alphaAffectsIntensity = false;
            lm.range = 1f;
            lm.intensity = 1f;
            lm.maxLights = 20;
            return (ps, tpl, cleanup);
        }

        static List<Light> ActiveModuleLights(ParticleSystem ps) =>
            ps.m_ModuleLights.Where(l => l != null && l.enabled).ToList();

        static void DisposeAll(List<Object> cleanup)
        {
            foreach (var o in cleanup)
                if (o != null) Object.DestroyImmediate(o);
        }

        [Fact]
        public void MeasuredDistributionColorSizeScaleSpotAndTemplatesMatchEditor()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string boxKey = "ParticleSystem.LightsModule Box/Pyramid template light";
            Unbound.Runtime.Stubs.Forget(boxKey);
            var allCleanup = new List<Object>();
            try
            {
                // 1. useParticleColor true replaces template.color; false uses template.color.
                {
                    var (ps, tpl, c) = Make(templateColor: new Color(0.2f, 0.8f, 0.4f, 1f));
                    allCleanup.AddRange(c);
                    ps.Play();
                    ps.Emit(new ParticleSystem.EmitParams
                    {
                        position = new Vector3(1f, 2f, 3f),
                        startColor = new Color32(255, 64, 128, 128),
                        startLifetime = 10f,
                        applyShapeToPosition = false,
                    }, 1);
                    ps.UpdateModuleLights();
                    var light = Assert.Single(ActiveModuleLights(ps));
                    Assert.Equal(1f, light.color.r, 3);
                    Assert.Equal(64f / 255f, light.color.g, 3);
                    Assert.Equal(128f / 255f, light.color.b, 3);
                    Assert.Equal(2f, light.intensity, 3);

                    var lm = ps.lights;
                    lm.useParticleColor = false;
                    lm.alphaAffectsIntensity = true;
                    ps.UpdateModuleLights();
                    light = Assert.Single(ActiveModuleLights(ps));
                    Assert.Equal(0.2f, light.color.r, 3);
                    Assert.Equal(0.8f, light.color.g, 3);
                    Assert.Equal(0.4f, light.color.b, 3);
                    Assert.Equal(2f * (128f / 255f), light.intensity, 3);
                }

                // 2. Non-random accumulator (ratio 0.5 -> indices 1, 3, 5) & birth persistence after ratio = 0.
                {
                    var (ps, _, c) = Make();
                    allCleanup.AddRange(c);
                    var lm = ps.lights;
                    lm.useRandomDistribution = false;
                    lm.ratio = 0.5f;
                    ps.Play();
                    for (int i = 0; i < 6; i++)
                        ps.Emit(new ParticleSystem.EmitParams { position = new Vector3(i, 0f, 0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                    lm.ratio = 0f;
                    ps.UpdateModuleLights();
                    var xs = ActiveModuleLights(ps).Select(l => Mathf.RoundToInt(l.transform.position.x)).ToArray();
                    Assert.Equal(new[] { 1, 3, 5 }, xs);
                }

                // 3. Seeded random distribution: single Emit(ep, 1) advances 4-lane batch vs Emit(6) sequential + SetParticles preserves FlagHasLight.
                {
                    var (ps1, _, c1) = Make();
                    allCleanup.AddRange(c1);
                    ps1.randomSeed = 12345u;
                    var lm1 = ps1.lights;
                    lm1.useRandomDistribution = true;
                    lm1.ratio = 0.5f;
                    ps1.Play();
                    for (int i = 0; i < 6; i++)
                        ps1.Emit(new ParticleSystem.EmitParams { position = new Vector3(i, 0f, 0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                    ps1.UpdateModuleLights();
                    var xsSingle = ActiveModuleLights(ps1).Select(l => Mathf.RoundToInt(l.transform.position.x)).ToArray();
                    Assert.Equal(new[] { 1, 2, 3, 4, 5 }, xsSingle);

                    var (ps2, _, c2) = Make();
                    allCleanup.AddRange(c2);
                    ps2.randomSeed = 12345u;
                    var lm2 = ps2.lights;
                    lm2.useRandomDistribution = true;
                    lm2.ratio = 0.5f;
                    ps2.Play();
                    ps2.Emit(6);
                    var buf = new ParticleSystem.Particle[6];
                    Assert.Equal(6, ps2.GetParticles(buf));
                    for (int i = 0; i < 6; i++) buf[i].position = new Vector3(i, 0f, 0f);
                    ps2.SetParticles(buf, 6);
                    ps2.UpdateModuleLights();
                    var xsBatch = ActiveModuleLights(ps2).Select(l => Mathf.RoundToInt(l.transform.position.x)).ToArray();
                    Assert.Equal(new[] { 4, 5 }, xsBatch);
                }

                // 4. sizeAffectsRange (3D billboard sqrt(x*y) vs 3D mesh cbrt(x*y*z)) and non-uniform transform scale cbrt(|sx*sy*sz|).
                {
                    var (ps, _, c) = Make(range: 1f);
                    allCleanup.AddRange(c);
                    var m = ps.main;
                    m.startSize3D = true;
                    m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                    ps.transform.localScale = new Vector3(1f, 4f, 2f); // cbrt(8) = 2
                    var lm = ps.lights;
                    lm.sizeAffectsRange = true;
                    var r = ps.GetComponent<ParticleSystemRenderer>();
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    ps.Play();
                    ps.Emit(new ParticleSystem.EmitParams { startSize3D = new Vector3(0.2f, 2.0f, 4.0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                    ps.UpdateModuleLights();
                    Assert.Equal(2f * Mathf.Sqrt(0.4f), Assert.Single(ActiveModuleLights(ps)).range, 3);

                    r.renderMode = ParticleSystemRenderMode.Mesh;
                    ps.UpdateModuleLights();
                    Assert.Equal(2f * MathF.Cbrt(1.6f), Assert.Single(ActiveModuleLights(ps)).range, 3);
                }

                // 5. Spot light orientation: velocity +Z, zero-velocity fallback +X, local rotated -90 deg Y -> world +Z.
                {
                    var (ps, _, c) = Make(type: LightType.Spot);
                    allCleanup.AddRange(c);
                    var m = ps.main;
                    m.simulationSpace = ParticleSystemSimulationSpace.Local;
                    ps.transform.rotation = Quaternion.Euler(0f, -90f, 0f);
                    ps.Play();
                    ps.Emit(new ParticleSystem.EmitParams { velocity = Vector3.zero, startLifetime = 10f, applyShapeToPosition = false }, 1);
                    ps.UpdateModuleLights();
                    var fwd = Assert.Single(ActiveModuleLights(ps)).transform.forward;
                    Assert.Equal(0f, fwd.x, 3);
                    Assert.Equal(0f, fwd.y, 3);
                    Assert.Equal(1f, fwd.z, 3);
                }

                // 6. Template validation: disabled/inactive allowed, Directional & baked skipped, renderer disabled suppresses, Box warns loudly.
                {
                    var (psDis, _, cDis) = Make(templateEnabled: false, templateActive: false);
                    allCleanup.AddRange(cDis);
                    psDis.Play();
                    psDis.Emit(1);
                    psDis.UpdateModuleLights();
                    Assert.Single(ActiveModuleLights(psDis));

                    psDis.GetComponent<ParticleSystemRenderer>().enabled = false;
                    psDis.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psDis));

                    psDis.GetComponent<ParticleSystemRenderer>().enabled = true;
                    psDis.Simulate(0.05f, false, false);
                    Assert.Single(ActiveModuleLights(psDis));

                    psDis.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    Assert.Empty(ActiveModuleLights(psDis));
                }
                {
                    var (psDir, _, cDir) = Make(type: LightType.Directional, templateEnabled: false);
                    allCleanup.AddRange(cDir);
                    psDir.Play();
                    psDir.Emit(1);
                    psDir.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psDir));
                }
                {
                    var (psBaked, tplBaked, cBaked) = Make(templateEnabled: false);
                    allCleanup.AddRange(cBaked);
                    tplBaked.lightmapBakeType = LightmapBakeType.Baked;
                    tplBaked.bakingOutput = new LightBakingOutput { isBaked = true, lightmapBakeType = LightmapBakeType.Baked };
                    psBaked.Play();
                    psBaked.Emit(1);
                    psBaked.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psBaked));
                }
                {
                    var (psBox, _, cBox) = Make(type: LightType.Box, templateEnabled: false);
                    allCleanup.AddRange(cBox);
                    psBox.Play();
                    psBox.Emit(1);
                    psBox.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psBox));
                    Assert.Equal(1, Hits(boxKey));
                }

                // 7. NaN range/intensity skipped cleanly; PlaybackState preserves lights RNG & accumulator.
                {
                    var (psNan, _, cNan) = Make(range: float.NaN, intensity: 2f);
                    allCleanup.AddRange(cNan);
                    psNan.Play();
                    psNan.Emit(1);
                    psNan.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psNan));
                }
                {
                    var (psState, _, cState) = Make();
                    allCleanup.AddRange(cState);
                    var lm = psState.lights;
                    lm.useRandomDistribution = false;
                    lm.ratio = 0.5f;
                    psState.Play();
                    psState.Emit(1); // acc = 0.5 (not lit)
                    var snap = psState.GetPlaybackState();
                    psState.Emit(1); // acc = 1.0 -> lit, acc = 0.0
                    psState.UpdateModuleLights();
                    Assert.Single(ActiveModuleLights(psState));
                    psState.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    psState.SetPlaybackState(snap); // restores acc = 0.5
                    psState.Emit(1); // acc = 1.0 -> lit immediately on 1st emit after restore
                    psState.UpdateModuleLights();
                    Assert.Single(ActiveModuleLights(psState));
                }

                // 8. 3D sizeAffectsRange when main.startSize3D == false (EmitParams.startSize3D and sizeOverLifetime.separateAxes).
                {
                    var (psEp, _, cEp) = Make(range: 1f);
                    allCleanup.AddRange(cEp);
                    var m = psEp.main;
                    m.startSize3D = false;
                    var lm = psEp.lights;
                    lm.sizeAffectsRange = true;
                    var r = psEp.GetComponent<ParticleSystemRenderer>();
                    r.renderMode = ParticleSystemRenderMode.Mesh;
                    psEp.Play();
                    psEp.Emit(new ParticleSystem.EmitParams { startSize3D = new Vector3(0.2f, 2.0f, 4.0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                    psEp.UpdateModuleLights();
                    Assert.Equal(MathF.Cbrt(1.6f), Assert.Single(ActiveModuleLights(psEp)).range, 3);

                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    psEp.UpdateModuleLights();
                    Assert.Equal(Mathf.Sqrt(0.4f), Assert.Single(ActiveModuleLights(psEp)).range, 3);
                }
                {
                    var (psSol, _, cSol) = Make(range: 1f);
                    allCleanup.AddRange(cSol);
                    var m = psSol.main;
                    m.startSize3D = false;
                    m.startSize = 1f;
                    var sol = psSol.sizeOverLifetime;
                    sol.enabled = true;
                    sol.separateAxes = true;
                    sol.x = new ParticleSystem.MinMaxCurve(0.2f);
                    sol.y = new ParticleSystem.MinMaxCurve(2.0f);
                    sol.z = new ParticleSystem.MinMaxCurve(4.0f);
                    var lm = psSol.lights;
                    lm.sizeAffectsRange = true;
                    var r = psSol.GetComponent<ParticleSystemRenderer>();
                    r.renderMode = ParticleSystemRenderMode.Mesh;
                    psSol.Play();
                    psSol.Emit(1);
                    psSol.UpdateModuleLights();
                    Assert.Equal(MathF.Cbrt(1.6f), Assert.Single(ActiveModuleLights(psSol)).range, 3);
                }

                // 9. Out-of-range and NaN ratio clamping (non-random accumulator not poisoned; random negative ratio does not advance RNG).
                {
                    var (psRatio, _, cRatio) = Make();
                    allCleanup.AddRange(cRatio);
                    var lm = psRatio.lights;
                    lm.useRandomDistribution = false;
                    psRatio.Play();
                    lm.ratio = float.NaN;
                    psRatio.Emit(1);
                    lm.ratio = -2f;
                    psRatio.Emit(3);
                    lm.ratio = 2f;
                    psRatio.Emit(2);
                    lm.ratio = 0f;
                    psRatio.Emit(1);
                    psRatio.UpdateModuleLights();
                    // Only the 2 emits while ratio == 2 (clamped to 1) are lit; NaN/-2 didn't poison, 2 didn't carry surplus to ratio == 0.
                    Assert.Equal(2, ActiveModuleLights(psRatio).Count);
                }
                {
                    var (psRngNeg, _, cRngNeg) = Make();
                    var (psRngZero, _, cRngZero) = Make();
                    allCleanup.AddRange(cRngNeg);
                    allCleanup.AddRange(cRngZero);
                    psRngNeg.randomSeed = psRngZero.randomSeed = 12345u;
                    var lmNeg = psRngNeg.lights;
                    var lmZero = psRngZero.lights;
                    lmNeg.useRandomDistribution = lmZero.useRandomDistribution = true;
                    psRngNeg.Play();
                    psRngZero.Play();
                    lmNeg.ratio = -1f;
                    lmZero.ratio = 0f;
                    psRngNeg.Emit(1);
                    psRngZero.Emit(1);
                    lmNeg.ratio = lmZero.ratio = 0.5f;
                    for (int i = 0; i < 6; i++)
                    {
                        psRngNeg.Emit(new ParticleSystem.EmitParams { position = new Vector3(i, 0f, 0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                        psRngZero.Emit(new ParticleSystem.EmitParams { position = new Vector3(i, 0f, 0f), startLifetime = 10f, applyShapeToPosition = false }, 1);
                    }
                    psRngNeg.UpdateModuleLights();
                    psRngZero.UpdateModuleLights();
                    var xsNeg = ActiveModuleLights(psRngNeg).Select(l => Mathf.RoundToInt(l.transform.position.x)).ToArray();
                    var xsZero = ActiveModuleLights(psRngZero).Select(l => Mathf.RoundToInt(l.transform.position.x)).ToArray();
                    Assert.Equal(xsZero, xsNeg);
                }

                // 10. Measured controls: SetParticles new slot, Emit(Particle), tiny template.intensity, zero transform scale.
                {
                    var (psSet, _, cSet) = Make();
                    allCleanup.AddRange(cSet);
                    psSet.Play();
                    psSet.SetParticles(new[] { new ParticleSystem.Particle { startSize = 1f, remainingLifetime = 10f, startLifetime = 10f, startColor = Color.white } }, 1);
                    psSet.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psSet));

#pragma warning disable 618
                    psSet.Emit(new ParticleSystem.Particle { startSize = 1f, remainingLifetime = 10f, startLifetime = 10f, startColor = Color.white });
#pragma warning restore 618
                    psSet.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psSet));
                }
                {
                    var (psTiny, _, cTiny) = Make(intensity: 0.0005f);
                    allCleanup.AddRange(cTiny);
                    var lm = psTiny.lights;
                    lm.intensity = 2000f;
                    psTiny.Play();
                    psTiny.Emit(1);
                    psTiny.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psTiny));
                }
                {
                    var (psZero, _, cZero) = Make(range: 100000f);
                    allCleanup.AddRange(cZero);
                    var m = psZero.main;
                    m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                    psZero.transform.localScale = Vector3.zero;
                    psZero.Play();
                    psZero.Emit(1);
                    psZero.UpdateModuleLights();
                    Assert.Equal(1f, Assert.Single(ActiveModuleLights(psZero)).range, 3);
                }

                // 11. Batched emission where a live lane dies and SettleBatch promotes a padding lane: all survivors stay lit at ratio = 1 (random & non-random).
                foreach (bool useRand in new[] { true, false })
                {
                    var (psBatch, _, cBatch) = Make();
                    allCleanup.AddRange(cBatch);
                    var m = psBatch.main;
                    m.startLifetime = new ParticleSystem.MinMaxCurve(0.01f, 0.1f);
                    var em = psBatch.emission;
                    em.enabled = true;
                    em.rateOverTime = 0f;
                    em.SetBursts(new[] { new ParticleSystem.Burst(0f, 2) });
                    var lm = psBatch.lights;
                    lm.useRandomDistribution = useRand;
                    lm.ratio = 1f;
                    // On seed 17, live lane 0 (0.0107s) expires in step 1 and SettleBatch promotes padding lane 3 (0.0676s) into slot 0.
                    psBatch.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    psBatch.randomSeed = 17u;
                    psBatch.Simulate(0.05f, false, true);
                    Assert.Equal(1, psBatch.particleCount);
                    var promoted = new ParticleSystem.Particle[1];
                    Assert.Equal(1, psBatch.GetParticles(promoted));
                    Assert.InRange(promoted[0].startLifetime, 0.06f, 0.075f);
                    Assert.Single(ActiveModuleLights(psBatch));

                    // Also check all seeds 1..30 so every surviving slot (original or promoted) stays lit.
                    for (uint seed = 1; seed <= 30; seed++)
                    {
                        psBatch.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                        psBatch.randomSeed = seed;
                        psBatch.Simulate(0.05f, false, true);
                        Assert.Equal(psBatch.particleCount, ActiveModuleLights(psBatch).Count);
                    }
                }

                // 12. Ring-buffer sub-emitter child overwriting existing slots stays lit (Finding #1 regression guard).
                foreach (bool useRand in new[] { true, false })
                {
                    var (psParent, _, cParent) = Make();
                    allCleanup.AddRange(cParent);
                    var pLights = psParent.lights;
                    pLights.enabled = false;

                    var (psChild, _, cChild) = Make();
                    allCleanup.AddRange(cChild);
                    var cm = psChild.main;
                    cm.maxParticles = 2;
                    cm.ringBufferMode = ParticleSystemRingBufferMode.PauseUntilReplaced;
                    var cem = psChild.emission;
                    cem.enabled = true;
                    cem.rateOverTime = 0f;
                    cem.SetBursts(new[] { new ParticleSystem.Burst(0f, 2) });
                    var cl = psChild.lights;
                    cl.useRandomDistribution = useRand;
                    cl.ratio = 1f;
                    psChild.transform.SetParent(psParent.transform, false);

                    var subs = psParent.subEmitters;
                    subs.enabled = true;
                    subs.AddSubEmitter(psChild, ParticleSystemSubEmitterType.Manual, ParticleSystemSubEmitterProperties.InheritNothing);

                    psParent.Play();
                    psParent.Emit(1);
                    psParent.TriggerSubEmitter(0);
                    psChild.UpdateModuleLights();
                    Assert.Equal(2, psChild.particleCount);
                    Assert.Equal(2, ActiveModuleLights(psChild).Count);

                    // Second sub-emission wraps and overwrites slots 0 and 1 in the full ring buffer.
                    psParent.TriggerSubEmitter(0);
                    psChild.UpdateModuleLights();
                    Assert.Equal(2, psChild.particleCount);
                    Assert.Equal(2, ActiveModuleLights(psChild).Count);
                }

                // 13. Zero-alpha particles with FlagHasLight still consume maxLights (measured: dist.maxLightsZeroAlpha).
                {
                    var (psZeroAlpha, _, cZeroAlpha) = Make();
                    allCleanup.AddRange(cZeroAlpha);
                    var lm = psZeroAlpha.lights;
                    lm.useRandomDistribution = false;
                    lm.ratio = 1f;
                    lm.maxLights = 2;
                    lm.alphaAffectsIntensity = true;
                    psZeroAlpha.Play();
                    for (int i = 0; i < 4; i++)
                    {
                        psZeroAlpha.Emit(new ParticleSystem.EmitParams
                        {
                            position = new Vector3(i, 0f, 0f),
                            startColor = new Color32(255, 255, 255, (byte)(i < 2 ? 0 : 255)),
                            startLifetime = 10f,
                            applyShapeToPosition = false,
                        }, 1);
                    }
                    psZeroAlpha.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psZeroAlpha));
                }

                // 14. Unaligned non-random batch (m_Count == 1 before 5 births): Emit(5) and Emit(ep, 5) both light slots 2 and 5.
                foreach (bool useEmitParams in new[] { false, true })
                {
                    var (psUnaligned, _, cUnaligned) = Make();
                    allCleanup.AddRange(cUnaligned);
                    var lm = psUnaligned.lights;
                    lm.useRandomDistribution = false;
                    lm.ratio = 0f;
                    psUnaligned.Play();
                    psUnaligned.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startLifetime = 10f, applyShapeToPosition = false }, 1);
                    lm.ratio = 0.5f;
                    if (useEmitParams)
                        psUnaligned.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startLifetime = 10f, applyShapeToPosition = false }, 5);
                    else
                        psUnaligned.Emit(5);
                    var buf = new ParticleSystem.Particle[6];
                    Assert.Equal(6, psUnaligned.GetParticles(buf));
                    for (int i = 0; i < 6; i++)
                    {
                        buf[i].position = new Vector3(i * 10f, 0f, 0f);
                        buf[i].startColor = new Color32(255, 255, 255, 255);
                        buf[i].startSize = 1f;
                    }
                    psUnaligned.SetParticles(buf, 6);
                    psUnaligned.UpdateModuleLights();
                    var active = ActiveModuleLights(psUnaligned);
                    Assert.Equal(2, active.Count);
                    Assert.Equal(20f, active[0].transform.position.x, 3);
                    Assert.Equal(50f, active[1].transform.position.x, 3);
                }

                // 15. ParticleSystemManager.UpdateAll updates module lights after IJobParticleSystem completes.
                {
                    float savedDt = Time.s_DeltaTime;
                    float savedUnscaledDt = Time.s_UnscaledDeltaTime;
                    bool savedFixed = Time.s_InFixedTimeStep;
                    try
                    {
                        Time.s_DeltaTime = 0.02f;
                        Time.s_UnscaledDeltaTime = 0.02f;
                        Time.s_InFixedTimeStep = false;
                        var (psJob, _, cJob) = Make();
                        allCleanup.AddRange(cJob);
                        var jm = psJob.main;
                        jm.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
                        var jobRunner = psJob.gameObject.AddComponent<LightJobMover>();
                        jobRunner.TargetPosition = new Vector3(7f, 0f, 0f);
                        jobRunner.TargetColor = new Color32(0, 255, 0, 255);
                        psJob.Play();
                        psJob.Emit(new ParticleSystem.EmitParams { position = Vector3.zero, startColor = new Color32(255, 0, 0, 255), startLifetime = 10f, applyShapeToPosition = false }, 1);
                        Unbound.Runtime.ParticleSystemManager.UpdateAll();
                        Unbound.Runtime.ParticleSystemManager.EndUpdateAll();
                        var light = Assert.Single(ActiveModuleLights(psJob));
                        Assert.Equal(7f, light.transform.position.x, 3);
                        Assert.Equal(0f, light.color.r, 3);
                        Assert.Equal(1f, light.color.g, 3);
                    }
                    finally
                    {
                        Time.s_DeltaTime = savedDt;
                        Time.s_UnscaledDeltaTime = savedUnscaledDt;
                        Time.s_InFixedTimeStep = savedFixed;
                    }
                }

                // 16. Deprecated Emit(Particle) strips FlagHasLight copied from another system's GetParticles.
                {
                    var (psSrc, _, cSrc) = Make();
                    allCleanup.AddRange(cSrc);
                    psSrc.Play();
                    psSrc.Emit(1);
                    var buf = new ParticleSystem.Particle[1];
                    Assert.Equal(1, psSrc.GetParticles(buf));
                    psSrc.UpdateModuleLights();
                    Assert.Single(ActiveModuleLights(psSrc));

                    var (psDst, _, cDst) = Make();
                    allCleanup.AddRange(cDst);
                    psDst.Play();
#pragma warning disable CS0618
                    psDst.Emit(buf[0]);
#pragma warning restore CS0618
                    psDst.UpdateModuleLights();
                    Assert.Empty(ActiveModuleLights(psDst));
                }
            }
            finally
            {
                Unbound.Runtime.Stubs.Forget(boxKey);
                DisposeAll(allCleanup);
            }
        }

        struct MoveAndTintParticleJob : IJobParticleSystem
        {
            public Vector3 Pos;
            public Color32 Col;

            public void Execute(ParticleSystemJobData jobData)
            {
                var px = jobData.positions.x;
                var py = jobData.positions.y;
                var pz = jobData.positions.z;
                var colors = jobData.startColors;
                for (int i = 0; i < jobData.count; i++)
                {
                    px[i] = Pos.x;
                    py[i] = Pos.y;
                    pz[i] = Pos.z;
                    colors[i] = Col;
                }
            }
        }

        sealed class LightJobMover : MonoBehaviour
        {
            public Vector3 TargetPosition;
            public Color32 TargetColor;

            void OnParticleUpdateJobScheduled()
            {
                var ps = GetComponent<ParticleSystem>();
                if (ps != null)
                    new MoveAndTintParticleJob { Pos = TargetPosition, Col = TargetColor }.Schedule(ps);
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLegacyPathWithoutMeasuredBirthFlags()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var (ps, _, cleanup) = Make(templateColor: new Color(0.5f, 0.5f, 0.5f, 1f));
            try
            {
                ps.Play();
                ps.Emit(new ParticleSystem.EmitParams { startColor = new Color32(255, 255, 255, 255), startLifetime = 10f, applyShapeToPosition = false }, 1);
                ps.UpdateModuleLights();
                var light = Assert.Single(ActiveModuleLights(ps));
                // Unmeasured path multiplies template.color * particleColor (0.5 vs 1.0).
                Assert.Equal(0.5f, light.color.r, 3);
            }
            finally
            {
                DisposeAll(cleanup);
            }
        }
    }
}
