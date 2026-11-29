# URP 2D Packed-Hex Prefab Overrides & TextureGenerator Secondary Textures Probe

Measures two Unity 6000.0.71f1 behaviours under URP 17 2D (Gamma color space):

1. **Packed-hex primitive/enum array prefab overrides (`grow.*`, `zero.*`, `variant.*`, `light.*`)**:
   - Base prefab `Assets/Prefabs/BaseHex.prefab` with packed little-endian hex serialized arrays
     (`int[]`, `List<int>`, `short[]`, `byte[]`, `bool[]`, `float[]`, byte enum `[]`, int enum `[]`)
     and `Assets/Prefabs/LightBase.prefab` (`Light2D` with `m_ApplyToSortingLayers` targeting only
     `Ground`).
   - Prefab variant `Assets/Prefabs/VariantHex.prefab` and scene `PrefabInstance` overrides in
     `Assets/Scenes/Main.unity` resizing (grow, shrink, shrink-to-zero) and editing elements while
     leaving earlier base elements untouched — including a `Light2D` instance adding `Characters`
     while preserving `Ground` at index 0, rendered against `Ground`, `Default`, and `Characters`
     sprites (`light.render.*`).
2. **`TextureGenerator.GenerateTexture` `secondarySpriteTextures` (`sec.*`)**:
   - Single and multiple generated sprites with `_NormalMap` / `_MaskTex` secondary textures,
     `AssetPostprocessor.OnPostprocessSprites` visibility (`sec.single.postprocess`), edge cases
     (null texture, empty/null name, duplicate names), and URP 2D normal-mapped lighting from `+X`
     and `-X` (`sec.lit_posX.*`, `sec.lit_negX.*`).

Numeric RGB values are compared with tolerance `1` (`run.py`); string and array keys match exactly.

## Usage

```bash
python3 tests/projects/urp2dprefabsecondary/run.py record --label run-a
python3 tests/projects/urp2dprefabsecondary/run.py record --label run-b
python3 tests/projects/urp2dprefabsecondary/run.py publish run-a run-b
python3 tests/projects/urp2dprefabsecondary/run.py gate
```
