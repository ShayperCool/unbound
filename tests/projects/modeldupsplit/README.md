# Duplicate node names, file-order mesh file IDs, and tangent/color vertex splitting

`make_models.py` writes synthetic ASCII FBX 7.4 files covering:

- `CrossLocalSorted.fbx`, `CrossLocalUnsorted.fbx`, `CrossGlobalSorted.fbx`,
  `CrossLegacyMeta.fbx`, `CrossVer21201Override.fbx`, and `CrossVer21202Default.fbx`: two parents
  in reverse alphabetical FBX file order (`ZParent` before `AParent`), each owning a mesh node
  named `Part` with distinct geometry, plus three identical sibling `Dup` nodes and a chained
  `Box` / `Box 1` / `Box` sibling collision. These test `meshes.nodeNameCollisionStrategy` 1 vs 0,
  legacy `serializedVersion <= 21201` defaulting an omitted `nodeNameCollisionStrategy` to
  strategy 0 while respecting an explicit `nodeNameCollisionStrategy: 1` (`CrossVer21201Override`),
  the `21202` boundary defaulting an omitted field to strategy 1 (`CrossVer21202Default`),
  `sortHierarchyByName` 1 vs 0 controls, and mesh `fileID` allocation in FBX file order.
- `SingleCollideGlobal.fbx` and `SingleCollideLocal.fbx`: a single top-level node `Same` with a
  child `Same`, confirming unique naming runs before single-root collapsing.
- `EmptyNameGlobal.fbx` and `EmptyNameLocal.fbx`: two empty-named sibling nodes under strategy 0
  vs strategy 1.
- `SplitCalc.fbx`: `normalImportMode: Calculate` and `tangentImportMode: Calculate` with a
  horizontal floor quad plus a collinear-UV vertical wall quad (producing fallback tangents
  `(1, 0, 0, -1)`), two repeated zero-area collinear triangles sharing zero-tangent vertices
  robust-normalized to `(0, 1, 0, -1)` and welded before splitting (14 verts instead of 16) plus a
  flipped-handedness zero-area triangle `(0, 1, 0, +1)`, and a `VertexColors` mesh verifying 8-bit
  `Color32` quantization before vertex splitting.
- `SplitBentHard.fbx` (`normalSmoothAngle: 0`) and `SplitBentSmooth.fbx`
  (`normalSmoothAngle: 180`): smoothing-angle controls on a bent pair of triangles.

`Assets/Scripts/ModelDupSplitProbe.cs` records exact hierarchy order, local positions, GameObject
and Mesh local file IDs, vertex/triangle counts, and per-vertex positions, normals, tangents, and
`Color32` values (tolerance 0).

    export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
    python3 tests/projects/modeldupsplit/make_models.py
    python3 tests/projects/modeldupsplit/run.py record --label A
    python3 tests/projects/modeldupsplit/run.py record --label B
    python3 tests/projects/modeldupsplit/run.py publish A B
    python3 tests/projects/modeldupsplit/run.py gate
