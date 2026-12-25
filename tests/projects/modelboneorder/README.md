# FBX Skinned Mesh Bone Order, Bindposes, and Root Bone

This probe measures `ModelImporter` `meshes.optimizeBones` (`0`, `1`, omitted), rig types
(`Legacy`, `Generic`, `Humanoid`), `sortHierarchyByName` (`0` vs `1`), `optimizeGameObjects` (`1`),
non-skeleton cluster links, zero-skeleton fallback, unweighted vertices on skinned meshes,
`SkinnedMeshRenderer.rootBone` selection, and an unpacked prefab referencing multi-mesh FBX
submeshes with full-skeleton `m_Bones`.

`make_models.py` authors 10 ASCII FBX 7.4 models, explicit Unity `.meta` files, and
`Assets/Resources/UnpackedMultiMesh.prefab`:

- `MultiSubset_OptOff`, `MultiSubset_OptOn`, `MultiSubset_Omitted`: 4 skeleton bones (`Hips`,
  `Spine`, `Head`, `LegL`) plus a `Null` node (`HelperNull`) where hierarchy DFS order,
  alphabetical order, FBX `NodeAttribute` declaration order (`LegL`, `Head`, `Hips`, `Spine`),
  and per-mesh cluster orders (`MeshA`: `[Spine, Hips]`, `MeshB`: `[Head, LegL]` with an
  unweighted vertex, `MeshC`: `[HelperNull, Spine]`) are all distinct.
- `MultiSubset_OptOff_Humanoid`, `MultiSubset_OptOff_Legacy`, `MultiSubset_OptOff_NoSort`,
  `MultiSubset_OptOff_OptGO`: rig-type, hierarchy-sort, and `optimizeGameObjects: 1` (with
  `avatarSetup: 1` so bone transforms are stripped) controls under `optimizeBones: 0`.
- `NoSkel_OptOff`, `NoSkel_OptOn`: skinned mesh referencing only `Null` nodes (zero skeleton
  attributes), contrasting unskinned `MeshRenderer` fallback when `optimizeBones: 0` against
  cluster-order skinning when `optimizeBones: 1`.
- `RootBone_OptOn`: disconnected subtrees (`MeshDisconnected` -> largest subtree `BigRoot`),
  equal-size subtrees (`MeshTie` -> last candidate `TieRoot2`), and self-rooted skinned mesh
  (`MeshSelf` -> `rootBone: null` with renderer-space `localBounds`).
- `UnpackedMultiMesh.prefab`: unpacked prefab whose `PartA` and `PartB` `SkinnedMeshRenderer`s
  reference `MeshA` and `MeshB` of `MultiSubset_OptOff.fbx` with full-skeleton `m_Bones`, posed
  and verified via both `BakeMesh` vertices and headless GPU `Camera.Render` + `ReadPixels`
  (global PNG comparison plus 4x4 per-tile RGB means).

## Contract and cause table

| Source | Documented guarantee or limitation | Measured context (`6000.0.71f1`) |
| --- | --- | --- |
| [ModelImporter](https://docs.unity3d.com/6000.0/Documentation/Manual/FBXImporter-Model.html) / `meshes.optimizeBones` | Strips unused bones per skinned mesh when enabled; preserves the full skeleton bone list when disabled. | Confirmed across `MultiSubset_*` and `NoSkel_*`: omitted `optimizeBones` defaults to `true`. When `false`, every skinned mesh across Legacy, Generic, and Humanoid rigs shares all FBX skeleton nodes in FBX `NodeAttribute` declaration order regardless of `sortHierarchyByName`; non-skeleton `Null` cluster links are excluded and remaining weights renormalized; unclustered skeleton slots keep identity bindposes; unweighted skinned vertices receive `(boneIndex0=0, weight0=1.0)`; zero-skeleton models fall back to `MeshRenderer`. When `true`, each skinned mesh keeps only its own cluster links in cluster order (including `Null` links). |
| [SkinnedMeshRenderer.rootBone](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SkinnedMeshRenderer-rootBone.html) | Root bone transform used for bounding-volume space. | Confirmed on `RootBone_OptOn`: skeleton bones are partitioned into ancestor subtrees ordered by ascending hierarchy depth; the subtree containing the most bones wins, with ties broken in favor of the last candidate root, and `null` when the winning root is the renderer's own transform. |
| [SkinnedMeshRenderer.BakeMesh](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SkinnedMeshRenderer.BakeMesh.html) | Bakes a posed snapshot using the renderer's `bones` and mesh's `bindposes`/`boneWeights`. | Confirmed on `UnpackedMultiMesh.prefab` via both `BakeMesh` vertices and GPU `Camera.Render` pixel readback (`unpacked_posed.png` and 4x4 per-tile RGB means). |

## Reference and gating

Two independent Unity `6000.0.71f1` GPU Editor captures agreed byte-for-byte on all keys and
`unpacked_posed.png` and were published under `Reference/unity-6000.0.71f1/`.
Numeric values gate at an absolute tolerance of `1e-4`; strings, booleans, and bone lists compare
exact.

```sh
python3 tests/projects/modelboneorder/run.py record --label <l1>
python3 tests/projects/modelboneorder/run.py record --label <l2>
python3 tests/projects/modelboneorder/run.py publish <l1> <l2>
python3 tests/projects/modelboneorder/run.py gate
```
