# treewind

Measures Nature shaders' `_Wind` and `_TerrainEngineBendTree` on standalone `Tree` components
and Terrain legacy trees against Unity 6000.0.71f1 (two agreeing Linux GPU batch Editor captures
in `Reference/unity-6000.0.71f1/`). Tolerance `1e-3`.

* `standalone.*`: standalone `Tree` (`windAsset == null`) `_Wind` with no wind, directional wind,
  rotated tree (`InverseTransformDirection`), non-uniformly scaled tree, negatively scaled
  `WindZone` parent, spatial and temporal pulse, spherical `WindZone` inside/outside (75% height
  target), multi-zone sum, disabled `WindZone`, non-`Tree` renderer control, and user
  `MaterialPropertyBlock` interaction.
* `terrain.*`: Terrain legacy tree `_Wind` and `_TerrainEngineBendTree` with no wind,
  `bendFactor = 0` vs `1`, diagonal directional wind, billboard cross-fade squash attenuation,
  pulsing wind on an offset terrain, and spherical wind on a scaled prototype/instance.

    python3 tests/projects/treewind/run.py --label L record   # twice, then publish
    python3 tests/projects/treewind/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/treewind/run.py gate
