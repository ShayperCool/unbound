# FBX Bake Axis Conversion for Animations and Deformers

This probe measures `ModelImporter.bakeAxisConversion` on rigged FBX models containing skinning
deformers (skeleton hierarchy, bind poses, bone weights), blend shape deformers (multi-frame
position and normal deltas, initial and animated `DeformPercent`), pivots/pre-rotations/non-XYZ
rotation orders, geometric transforms, root motion (`MotionT`/`MotionQ`), and Legacy/Generic
animation curves.

`make_models.py` authors 28 ASCII FBX 7.4 models and explicit Unity `.meta` files covering:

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
  (`ZupRh_CalcNorm_Unbaked`, `ZupRh_CalcNorm_Baked`, `ZupLh_CalcNorm_Baked`), `Calculate`
  (`ZupRh_ShapeNorm_Unbaked`, `ZupRh_ShapeNorm_Baked`), and `Import`
  (`ZupRh_ShapeImport_Unbaked`, `ZupRh_ShapeImport_Baked`).
- Single-root animated mesh under `preserveHierarchy: 0` vs `1` (`ZupRh_SingleRoot_Baked`,
  `ZupRh_Preserve_Baked`).
- Singular zero-scale rest bone across pivoted/unpivoted parents (`ZupRh_ZeroBone_Unbaked`,
  `ZupRh_ZeroBone_Baked`, `ZupRh_ZeroBoneNoPivot_Unbaked`, `ZupRh_ZeroBoneNoPivot_Baked`) and
  animated rotation + `ScalingPivot` + root motion on the zero-scale bone
  (`ZupRh_ZeroBoneAnim_Unbaked`, `ZupRh_ZeroBoneAnim_Baked`).

## Contract and cause table

| Source | Documented guarantee or limitation | Measured context (`6000.0.71f1`) |
| --- | --- | --- |
| [ModelImporter.bakeAxisConversion](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ModelImporter-bakeAxisConversion.html) | Converts file coordinate system directly into mesh geometry, transforms, and animations rather than applying a compensating root rotation. | Confirmed across Z-up RH, Y-up RH, Z-up LH, and Y-up LH rigs: vertices, normals, tangents, blend shape deltas, bind poses, local transforms, animation curves, root motion, and `SkinnedMeshRenderer.localBounds` all transform by the signed axis permutation into Unity's left-handed Y-up +Z-forward space. When pivot/rotation-order conversion runs on a node with no keyed TRS curves (such as Z-up to Y-up `bakeAxisConversion`), near-zero rest scale components within `1e-6` of zero become `1.0` (`ZupRh_ZeroBone_Baked`, `ZupRh_ZeroBoneNoPivot_Baked`); unbaked nodes without own pivots keep `[0, 0, 0]` even under a pivoted parent (`ZupRh_ZeroBone_Unbaked`); converted nodes with keyed TRS curves keep `[0, 0, 0]` and collapse rotation to identity (`ZupRh_ZeroBoneAnim_*`). |
| [ModelImporter.importBlendShapeNormals](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/ModelImporter-importBlendShapeNormals.html) | Controls whether blend shape normals are imported, calculated, or omitted. | Confirmed on `*_CalcNorm_*`, `*_ShapeNorm_*`, and `*_ShapeImport_*`: when `None`, blend shape tangent deltas are omitted too; when `Import`, shaped normals (`base + delta`) are robustly normalized before subtracting the base normal; when `Calculate`, blend shape normals use the same edge-smooth fan normal calculation as the base mesh with shaped face normals/areas and base corner angles, and MikkTSpace tangents run on the unsplit faces. |
| [Renderer.localBounds](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Renderer-localBounds.html) | Precomputed skinned bounds reflect imported animations for Legacy rigs. | Confirmed on `ZupRh_Legacy_Unbaked` vs `ZupRh_Legacy_Baked`, and with blend shapes (`bone_boxes` transforms per-vertex mesh-space min/max across base and all blend shape frames into each influencing bone's bind space). |
| [SkinnedMeshRenderer.BakeMesh](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SkinnedMeshRenderer.BakeMesh.html) | Bakes a snapshot of the skinned mesh into the renderer's local space. | Confirmed on `ZupRh_ZeroBoneNoPivot_Unbaked`, `ZupRh_ZeroBone_Unbaked`, and `ZupRh_ZeroBoneAnim_*`: bone matrices are multiplied into the renderer's bake space before skinning so a singular zero bindpose stays zero instead of adding the renderer's inverse translation. |

## Reference and gating

Two independent Unity `6000.0.71f1` GPU Editor captures (`a016-n11` and `a016-n12`, kept outside Git)
agreed byte-for-byte on all 4,274 keys and were published under `Reference/unity-6000.0.71f1/`.
Numeric values gate at an absolute tolerance of `1e-4`; strings, booleans, and triangle indices
compare exact.

```sh
python3 tests/projects/modelbakeaxis/run.py record --label <l1>
python3 tests/projects/modelbakeaxis/run.py record --label <l2>
python3 tests/projects/modelbakeaxis/run.py publish <l1> <l2>
python3 tests/projects/modelbakeaxis/run.py gate
```
