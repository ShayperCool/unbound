# TerrainCallbacks probe

Measures `UnityEngine.TerrainCallbacks.heightmapChanged` and `UnityEngine.TerrainCallbacks.textureChanged`
firing conditions, `RectInt` regions, `synched` flags, `textureName`, and `Terrain` user fan-out
(zero users, single user, multiple users including disabled/inactive terrains) across `TerrainData`
heightmap, hole, and alphamap mutations against the Unity 6000.0.71f1 Editor (exact string/int/bool
comparisons, tolerance `0`).

## Usage

```bash
python3 tests/projects/terraincallbacks/run.py record --label run-a
python3 tests/projects/terraincallbacks/run.py record --label run-b
python3 tests/projects/terraincallbacks/run.py publish run-a run-b
python3 tests/projects/terraincallbacks/run.py gate
```
