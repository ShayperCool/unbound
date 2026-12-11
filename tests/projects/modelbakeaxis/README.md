# FBX Bake Axis Conversion for Animations and Deformers

This probe measures `ModelImporter.bakeAxisConversion` on rigged FBX models containing skinning
deformers (skeleton hierarchy, bind poses, bone weights), blend shape deformers (multi-frame
position and normal deltas, initial and animated `DeformPercent`), pivots/pre-rotations/non-XYZ
rotation orders, geometric transforms, root motion (`MotionT`/`MotionQ`), and Legacy/Generic
animation curves.

`make_models.py` authors 21 ASCII FBX 7.4 models and explicit Unity `.meta` files covering:

- Right-handed Z-up (`ZupRh_Unbaked` vs `ZupRh_Baked`), right-handed Y-up (`YupRh_Unbaked` vs
  `YupRh_Baked`), left-handed Z-up (`ZupLh_Baked`), and left-handed Y-up (`YupLh_Baked`) rigs with
  a 3-bone skeleton (`Hips`/`Spine`/`Tip`), pre-rotation, non-XYZ rotation order (`ZXY`), rotation
  and scaling pivots, constant scale removal, root motion (`motionNodeName: Rig/Hips`), and an
  animated 2-frame blend shape.
- Geometric transforms on the skinned mesh (`ZupRh_MeshGeo_Unbaked`, `ZupRh_MeshGeo_Baked`) and
  imported tangents/binormals with both handedness signs (`ZupRh_ImpTan_Unbaked`,
  `ZupRh_ImpTan_Baked`, `ZupLh_ImpTan_Baked`).
- Legacy animation compression (`KeyframeReduction`) and animated `SkinnedMeshRenderer.localBounds`
  (`ZupRh_Legacy_Unbaked` vs `ZupRh_Legacy_Baked`).
- Calculated normals and MikkTSpace tangents with blend shape normals set to `None`
  (`ZupRh_CalcNorm_Unbaked`, `ZupRh_CalcNorm_Baked`, `ZupLh_CalcNorm_Baked`) and `Calculate`
  (`ZupRh_ShapeNorm_Unbaked`, `ZupRh_ShapeNorm_Baked`).
- Single-root animated mesh under `preserveHierarchy: 0` vs `1` (`ZupRh_SingleRoot_Baked`,
  `ZupRh_Preserve_Baked`).
- Near-zero rest scale bone under axis-permuting `bakeAxisConversion` (`ZupRh_ZeroBone_Baked`).

## Contract and cause table

| Source | Documented guarantee or limitation | Measured context (`6000.0.71f1`) |
| --- | --- | --- |
| [ModelImporter.bakeAxisConversion](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ModelImporter-bakeAxisConversion.html) | Converts file coordinate system directly into mesh geometry, transforms, and animations rather than applying a compensating root rotation. | Confirmed across Z-up RH, Y-up RH, Z-up LH, and Y-up LH rigs: vertices, normals, tangents, blend shape deltas, bind poses, local transforms, animation curves, root motion, and `SkinnedMeshRenderer.localBounds` all transform by the signed axis permutation into Unity's left-handed Y-up +Z-forward space. Under axis-permuting `bakeAxisConversion` (Z-up to Y-up), unkeyed rest scale components within `1e-6` of zero are replaced with `1.0` during rotation-order/pivot conversion (`ZupRh_ZeroBone_Baked`). |
| [ModelImporter.importBlendShapeNormals](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ModelImporter-importBlendShapeNormals.html) | Controls whether blend shape normals are imported, calculated, or omitted. | Confirmed on `*_CalcNorm_*` vs `*_ShapeNorm_*`: when `blendShapeNormalImportMode` is `None`, blend shape tangent deltas are omitted too; when `Calculate`, blend shape normals use the same edge-smooth fan normal calculation as the base mesh with shaped face normals/areas and base corner angles, and MikkTSpace tangents run on the unsplit faces. |
| [Renderer.localBounds](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Renderer-localBounds.html) | Precomputed skinned bounds reflect imported animations for Legacy rigs. | Confirmed on `ZupRh_Legacy_Unbaked` vs `ZupRh_Legacy_Baked`, and with blend shapes (`bone_boxes` transforms per-vertex mesh-space min/max across base and all blend shape frames into each influencing bone's bind space). |

## Reference and gating

Two independent Unity `6000.0.71f1` GPU Editor captures (`a016-n9` and `a016-n10`, kept outside Git)
agreed byte-for-byte on all 3,126 keys and were published under `Reference/unity-6000.0.71f1/`.
Numeric values gate at an absolute tolerance of `1e-4`; strings, booleans, and triangle indices
compare exact.

```sh
python3 tests/projects/modelbakeaxis/run.py record --label <l1>
python3 tests/projects/modelbakeaxis/run.py record --label <l2>
python3 tests/projects/modelbakeaxis/run.py publish <l1> <l2>
python3 tests/projects/modelbakeaxis/run.py gate
```
