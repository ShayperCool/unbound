# Cloth inter-collision and clothGravity probe

Measures NvCloth inter-collision between two `Cloth` instances (`Physics.interCollisionSettingsToggle`,
`Physics.interCollisionDistance`, `Physics.interCollisionStiffness`, `Physics.IgnoreLayerCollision`
with differing-layer allowed, differing-layer ignored, and same-layer ignored controls,
`Cloth.SetSelfAndInterCollisionIndices`, rotated cloth frames) and `Physics.clothGravity` (initial
and runtime changes) against the Unity 6000.0.71f1 Editor (position tolerance `0.005`, matching
`tests/projects/cloth/compare.py`).

## Usage

```bash
python3 tests/projects/clothintercollision/run.py record --label run-a
python3 tests/projects/clothintercollision/run.py record --label run-b
python3 tests/projects/clothintercollision/run.py publish run-a run-b
python3 tests/projects/clothintercollision/run.py gate
```
