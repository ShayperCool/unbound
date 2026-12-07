# spritev2

Measures Unity 6000.0.71f1 loading of Sprite (classID 213) YAML assets using:
- Top-level `Sprite` `serializedVersion: 2`.
- `m_RD` (`SpriteRenderData`) `serializedVersion: 2` with full fields, with omitted newer fields
  (`m_Bindpose`, `secondaryTextures`, `downscaleMultiplier`, `alphaTexture`, `m_PhysicsShape`),
  with empty `m_SourceSkin`, and with populated `m_SourceSkin` bone weights.

## Recording

```bash
python3 tests/projects/spritev2/run.py record --label run1
python3 tests/projects/spritev2/run.py record --label run2
python3 tests/projects/spritev2/run.py publish run1 run2
```

## Checking

```bash
python3 tests/projects/spritev2/run.py gate
```
