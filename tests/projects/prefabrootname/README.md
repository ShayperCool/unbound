# Prefab root name probe

Measures how the Unity 6000.0.71f1 Editor names a `.prefab` asset's root `GameObject` when its
YAML `m_Name` differs from the asset's filename stem:
- plain `.prefab` copies (`LoadAssetAtPath`, `LoadAllAssetsAtPath`, `Resources.Load`,
  `InstantiatePrefab`, `Object.Instantiate`, `LoadPrefabContents`, `EditorUtility.IsDirty`, child
  untouched, dotted/spaced stems);
- prefab variant copies (with and without an `m_Name` modification);
- nesting prefabs and scenes referencing renamed plain prefabs and variants (without and with an
  explicit `m_Name` modification);
- `PrefabUtility.SaveAsPrefabAsset` nesting a renamed prefab;
- `AssetPostprocessor.OnPostprocessPrefab` two-hook ordering and root name restoration;
- `AssetDatabase.MoveAsset` (same stem), `CopyAsset` (same and different stem), and `RenameAsset`
  on plain prefabs and variants (in-memory name, `IsDirty`, on-disk YAML `m_Name`, subsequent
  `SavePrefabAsset`, and scene expansion after rename).

Recorded in batch mode (`-nographics`, two agreeing captures; OS-independent YAML/AssetDatabase
behaviour). Exact comparison (tolerance 0).
