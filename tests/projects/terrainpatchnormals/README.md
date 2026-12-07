# Terrain patch vertex normals probe

Measures non-instanced terrain patch mesh vertex normals in Unity `6000.0.71f1` (Linux GPU) by
rendering a 2x2 grid of 33x33 terrains (`32 x 10 x 32` world units each) orthographically from
above with an unlit normal-output shader (`float4(v.normal, 1.0)` into `ARGBFloat`) and reading back
interior, border, seam, and corner normals:

1. `unconnected`: standalone sloped tile `SW` (border vertices clamp out-of-bounds samples rather
   than extrapolating linearly).
2. `connected`: 2x2 grid (`SW`, `SE`, `NW`, `NE`) linked reciprocally via `Terrain.SetNeighbors`
   at the same elevation (`SW` east/north seams and `SE` west seam match the continuous slope;
   unconnected `SW` west/south edges stay clamped).
3. `diagonal_edit`: raising only `NE(1, 1)` while `SW`/`SE`/`NW` heights stay unchanged tests
   whether `SW`'s `(32, 32)` corner normal samples across the diagonal neighbour, plus a
   disconnected control restoring `SW`'s corner normal.
4. `vertical_offset` and `common_shift`: raising `SE.transform.position.y` by `+2` tests relative
   vertical offset across the east seam, and shifting all four tiles together by `+20` in Y tests
   elevation invariance.

Record two independent GPU Editor captures and publish when identical:

    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/terrainpatchnormals/run.py record --label A
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/terrainpatchnormals/run.py record --label B
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/terrainpatchnormals/run.py publish A B
    UNBOUND=/path/to/unbound python3 tests/projects/terrainpatchnormals/run.py gate
