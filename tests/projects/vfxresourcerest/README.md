# vfxresourcerest

Measures Unity 6000.0.71f1 Editor behaviour for the remaining Visual Effect Graph editor/runtime helpers:
- `UnityEditor.VFX.VisualEffectUtility.GetExpression*` (all 12 typed queries: `Bool`, `Int`, `UInt`, `Float`, `Vector2`, `Vector3`, `Vector4`, `Matrix4x4`, `Texture`, `Mesh`, `AnimationCurve`, `Gradient`), including out-of-range index, type-mismatch, and null effect handling.
- `UnityEditor.VFX.VisualEffectResource.SetValueSheet` (full and partial constant value sheet updates on live and newly bound `VisualEffect` instances, override preservation and `ResetOverride`, legacy `<Texture>`/`<Mesh>` containers, `AnimationCurve`/`Gradient` snapshot cloning, and validation errors).
- `UnityEditor.VFX.VisualEffectResource.ValidateAsset`, `SetAssetPath` (missing paths and own path), `DeleteAtPath` (cached resource eviction vs preserved `VisualEffectAsset`, `AssetDatabase.GetAssetPath`, compiled shaders/materials, and disk file), and `ShowGeneratedShaderFile` (invalid index error handling), including direct `LogType.Error` capture.
- `UnityEngine.VFX.VFXManager.ResyncMaterials` (valid asset with `onSetupMaterial`/material-state/`VFXRenderer` settings and dirty-state checks, and null asset).

## Reference

`Reference/unity-6000.0.71f1/values.jsonl` was published from two independent agreeing Unity 6000.0.71f1 Linux GPU Editor captures.

## Running

```bash
python3 tests/projects/vfxresourcerest/run.py gate
```
