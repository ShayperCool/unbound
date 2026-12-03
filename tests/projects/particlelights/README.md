# particlelights

Measures `ParticleSystem.LightsModule` GPU lighting in the Built-in Render Pipeline (Play mode)
against Unity 6000.0.71f1 (two byte-identical Linux GPU batch Editor captures in
`Reference/unity-6000.0.71f1/`). Tolerance `2e-2`.

* `color.*`: `useParticleColor` on vs off with a non-white template light color, plus
  `colorOverLifetime` modulation.
* `template.*`: disabled template `Light`, inactive template `GameObject`, unbaked vs baked
  `LightmapBakeType.Baked` template, `LightType.Directional` template, `cullingMask` filtering,
  and sub-threshold `template.intensity < 0.001` scaled by `LightsModule.intensity`.
* `alpha.*`: `alphaAffectsIntensity` on vs off with partial particle alpha.
* `size.*`, `scale.*`: `sizeAffectsRange` off, 1D size, 3D billboard size (geometric mean of X,Y,
  both out-of-range and in-range), 3D mesh size (geometric mean of X,Y,Z, with `startSize3D` on
  and with `EmitParams.startSize3D` alone), non-uniform `ParticleSystem` transform scale
  (unsaturated `cbrt`), zero transform scale with large template range (`1e-5` clamp), and
  `ParticleSystemScalingMode.Local` under a scaled parent.
* `spot.*`: `LightType.Spot` particle light orientation along particle velocity (`+Z`, `+X`,
  zero-velocity fallback `+X`, and local-space rotated `-90 deg Y` transforming `+X` to world `+Z`).
* `dist.*`: non-random accumulator distribution (`ratio = 0.5`, `ratio = 0.34`, plus unaligned
  `Emit(5)` and `Emit(EmitParams, 5)` batches from `m_Count == 1`), seeded random
  distribution (single `Emit(ep, 1)` 4-lane batch advancement vs single `Emit(6)` sequential batch
  with `SetParticles`), `maxLights` cap (including zero-alpha particles ahead of opaque particles
  under `alphaAffectsIntensity`), birth-time persistence after setting `ratio = 0`, and
  new-slot `SetParticles` / deprecated `Emit(Particle)` controls.
* `curve.*`: seeded `TwoConstants` `range` and `intensity` draws.
* `life.*`: `ParticleSystemRenderer.enabled = false`, `Simulate()` while paused,
  `Stop(StopEmittingAndClear)`, and `FindObjectsByType<Light>` hiding.

    python3 tests/projects/particlelights/run.py --label L record   # twice, then publish
    python3 tests/projects/particlelights/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/particlelights/run.py gate
