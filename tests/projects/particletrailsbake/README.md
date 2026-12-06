# particletrailsbake

Parity probe for `ParticleSystem.GetTrails` / `SetTrails` (including `ParticleSystem.Trails`
capacity, uninitialized/presized structs, disabled trails, cross-system and index-shifted
restores, `dieWithParticles`, and `Tile` texture offsets) and `ParticleSystemRenderer.BakeMesh` /
`BakeTrailsMesh` / `BakeTexture` / `BakeTrailsTexture` (including all
`ParticleSystemBakeMeshOptions` flags, obsolete `useTransform` overloads, camera overloads,
non-uniform and negative scales, parent scales, simulation spaces, scaling modes, render modes,
and pre-allocated texture scratch memory past the baked region) against Unity 6000.0.71f1.

Tolerance: `1e-3` on numeric values; strings, booleans, counts, and indices compare exactly.

## Usage

```bash
python3 tests/projects/particletrailsbake/run.py record --label run1
python3 tests/projects/particletrailsbake/run.py record --label run2
python3 tests/projects/particletrailsbake/run.py publish run1 run2
python3 tests/projects/particletrailsbake/run.py gate
```
