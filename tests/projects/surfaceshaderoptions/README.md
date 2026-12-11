# Surface shader options

Unity 6000.0.71f1 reference probe for `#pragma surface` options (`nofog`, `fullforwardshadows`,
`nodirlightmap`, `alpha:fade`, `noforwardadd`) and `multi_compile_fwdbase` /
`multi_compile_prepassfinal` with `nodirlightmap`.

## Controls

- `Probe/SurfPlain` (no options) vs `Probe/SurfNoFog`, `Probe/SurfFullFwdShadows`,
  `Probe/SurfNoDirLightmap`, `Probe/SurfAlphaFade`, `Probe/SurfAlphaFadeFullShadows`,
  `Probe/SurfCombined`, `Probe/SurfStandardAlphaFade`, `Probe/SurfNoFwdAdd`.
- Direct `#pragma multi_compile_fwdbase nodirlightmap` and
  `#pragma multi_compile_prepassfinal nodirlightmap`.
- Rendered GPU controls comparing `SurfPlain` vs `SurfNoFog` under linear fog, `SurfPlain` vs
  `SurfAlphaFade` / `SurfStandardAlphaFade` at 50% alpha over a blue background, `SurfCombined`
  under fog with alpha blending (numeric channel tolerance `0.02`), and unshadowed compile/render
  sanity checks for `SurfNoDirLightmap` / `SurfFullFwdShadows` (`SurfNoFwdAdd` is metadata-only).

## Running

```bash
python3 tests/projects/surfaceshaderoptions/run.py record --label r1
python3 tests/projects/surfaceshaderoptions/run.py record --label r2
python3 tests/projects/surfaceshaderoptions/run.py publish r1 r2
python3 tests/projects/surfaceshaderoptions/run.py gate
```
