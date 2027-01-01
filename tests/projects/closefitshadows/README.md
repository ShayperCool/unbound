# CloseFit directional shadows probe

Built-in Render Pipeline directional cast shadows under `ShadowProjection.CloseFit` compared
against `ShadowProjection.StableFit` controls, multi-cascade linear splits, and opaque receiver
bounding controls.

## Cases

- `narrow_close_hard.png`: narrow FOV (`10 deg`) + `shadowDistance = 100` + `CloseFit` hard
  directional shadow of a thin elevated rod over a receiver board (stays sharp under `CloseFit`).
- `narrow_close_soft.png`: same narrow-FOV `CloseFit` scene under soft screen-space shadows.
- `control_narrow_stable_hard.png`: exact same narrow-FOV scene under `StableFit` control
  (sphere fit widens the shadow frustum ~42x).
- `wide_close_cascades2.png`: `45 deg` FOV, 2-cascade `CloseFit` hard shadows with an empty near
  cascade and populated far cascade.
- `wide_close_cascades4.png`: `45 deg` FOV, 4-cascade `CloseFit` soft shadows across near and far
  pillars.
- `control_receiver_bounds.png`: narrow-FOV `CloseFit` with extra `receiveShadows = false`,
  transparent (`renderQueue = 3000`), and offscreen meshes verifying none bloat the shadow fit.
- `control_no_receivers.png`: zero opaque receivers under `CloseFit` (shadows skipped cleanly).
- `fade_close_band.png` and `control_fade_stable_band.png`: receiver strip spanning the far
  shadow-fade zone (`shadowDistance = 25`), contrasting `CloseFit` linear-Z fade (`-4`, `w = 0`)
  against `StableFit` radial fade (`-2.5`, `w = 1`).
- `events.txt`: records error count (`0`).

## Running and recording

```sh
python3 tests/projects/closefitshadows/run.py gate --release 6000.0.71f1
```

Record and publish Unity `6000.0.71f1` Editor references (two independent byte-identical repeats
per backend, on private project copies):

```sh
python3 tests/projects/closefitshadows/run.py record --release 6000.0.71f1 --label rec
python3 tests/projects/closefitshadows/run.py publish --release 6000.0.71f1 --label rec --overwrite
```
