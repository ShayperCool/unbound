# vfxresourcerest

Measures Unity 6000.0.71f1 Editor behaviour for the remaining Visual Effect Graph editor/runtime helpers:
- `UnityEditor.VFX.VisualEffectUtility.GetExpression*` (all 12 typed queries: `Bool`, `Int`, `UInt`, `Float`, `Vector2`, `Vector3`, `Vector4`, `Matrix4x4`, `Texture`, `Mesh`, `AnimationCurve`, `Gradient`), including out-of-range index, type-mismatch, and null effect handling.
- `UnityEditor.VFX.VisualEffectResource.SetValueSheet` (in-place constant value updates on a compiled graph and reflection on live `VisualEffect` instances).
- `UnityEditor.VFX.VisualEffectResource.ValidateAsset`, `SetAssetPath`, `DeleteAtPath`, and `ShowGeneratedShaderFile` (invalid index error handling).
- `UnityEngine.VFX.VFXManager.ResyncMaterials` (valid asset and null asset).

## Reference

`Reference/unity-6000.0.71f1/values.jsonl` was published from two independent agreeing Unity 6000.0.71f1 Linux GPU Editor captures.

## Running

```bash
python3 tests/projects/vfxresourcerest/run.py gate
```
