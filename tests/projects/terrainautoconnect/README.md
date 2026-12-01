# Terrain auto-connect probe

Measures Unity 6000.0.71f1 Play-mode behavior for `Terrain.allowAutoConnect`,
`Terrain.groupingID`, `Terrain.SetConnectivityDirty()`, `Terrain.SetNeighbors()`,
`TerrainUtility.AutoConnect()`, and neighbor link updates across creation,
explicit `Camera.Render()`, frame updates (`yield return null`), property edits,
enable/disable, `SetActive`, transform movement, and destruction.

## Recording

```bash
python3 tests/projects/terrainautoconnect/run.py record --label run1
python3 tests/projects/terrainautoconnect/run.py record --label run2
python3 tests/projects/terrainautoconnect/run.py publish run1 run2
```

## Running

```bash
python3 tests/projects/terrainautoconnect/run.py gate
```
