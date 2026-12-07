# prefabstructuralsaves

Measures structural prefab save operations, `SaveAsPrefabAssetAndConnect`, and dependent prefab reload with open `LoadPrefabContents` sessions in Unity 6000.0.71f1 (EditMode Unity Test Framework, batch mode, no graphics).

Covers:
- **Nested instances in variants and plain prefabs (`nested.*`)**:
  - `SaveAsPrefabAsset` of a prefab instance holding an added nested prefab instance (variant with two `PrefabInstance` documents, stripped parent/child `Transform` linkage, `m_AddedGameObjects`, document ordering, and round-trip instantiation).
  - Plain root wrapping an instance that holds an added nested instance.
  - Variant of an outer prefab that already nests an inner prefab (single `PrefabInstance` overriding the nested child).
- **Removed GameObjects (`removed.*`)**:
  - Variant of an instance with a child (`ParentChild` -> `GrandChild`) destroyed in-session via `DestroyImmediate`: non-recursive `m_RemovedGameObjects` (lists only `ParentChild`), `HasPrefabInstanceAnyOverrides`, and round-trip instantiation.
  - Variant of an instance loaded from a scene with `m_RemovedGameObjects`, plus a base-save control adding a new sibling while keeping the removed child absent.
- **Missing-prefab instances (`missing.*`)**:
  - In-session deleted prefab (`AssetDatabase.DeleteAsset` while live scene instance remains): `SaveAsPrefabAsset` and `SaveAsPrefabAssetAndConnect` succeed as Regular prefabs.
  - Scene-loaded missing-prefab placeholder without scene backup: both `SaveAsPrefabAsset` and `SaveAsPrefabAssetAndConnect` throw `ArgumentException` and write no file.
- **Overwriting existing prefabs, `SaveAsPrefabAssetAndConnect`, contents, persistent assets, and cycles (`overwrite.*`)**:
  - `SaveAsPrefabAssetAndConnect` of a plain hierarchy over an existing prefab (`InteractionMode.UserAction`): hierarchy fileID matching preserves `OtherInst`'s override on `KeepChild.BoxCollider.size`, updates `OtherInst` and dependent variant `ExistVar`, preserves external scene reference as an override on the connected root, fires `prefabInstanceUpdated` for both roots, and publishes one `UpdatePrefabInstances` event alongside `ChangeGameObjectStructureHierarchy` and `CreateAssetObject`.
  - `SaveAsPrefabAssetAndConnect` of an instance to a new path (`UserAction` vs `AutomatedAction` event control), over its own Regular or Variant prefab, and over another existing prefab (`Regular -> Variant`).
  - `SaveAsPrefabAssetAndConnect` of a plain hierarchy over an existing Variant (`Variant -> Regular`), updating live scene instances.
  - `SaveAsPrefabAsset` and `SaveAsPrefabAssetAndConnect` of `LoadPrefabContents` (Regular and Variant) to same, new, and other existing paths.
  - `SaveAsPrefabAsset` of a persistent prefab asset to a new path.
  - Cyclic nesting detection (`ArgumentException: Cyclic nesting detected`) vs non-cyclic save control.
- **Dependent reload with open `LoadPrefabContents` (`openContents.*`)**:
  - Opening `LoadPrefabContents` for both a nesting prefab (`Outer3`) and a variant (`Var3`) before editing and saving `Base3`: `Base3` save reloads both assets, merges both open preview-scene contents in place (preserving root and nested overrides while propagating `Base3`'s new field value and added `SphereCollider`), fires `prefabInstanceUpdated` for both open contents instances, and allows clean subsequent `SaveAsPrefabAsset` of both contents.
