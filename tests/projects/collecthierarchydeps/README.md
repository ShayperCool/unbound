# collecthierarchydeps

Records Unity 6000.0.71f1 Editor behaviour (batch mode) for:

- `hierarchy.*`: `EditorUtility.CollectDeepHierarchy(Object[])` (null/empty/destroyed roots, single
  `GameObject`, multi-level hierarchy with inactive child and components, overlapping/duplicate
  roots, `Transform`/component roots, non-hierarchy assets, prefab root)
- `deps.*`: `EditorUtility.CollectDependencies(Object[])` (null/empty/destroyed roots, leaf assets,
  materials & variants, shaders with Fallback/UsePass, sprite sub-asset, `ScriptableObject`, prefab
  root, `GameObject` with `MeshFilter`, `MeshRenderer`, custom `MonoBehaviour` with
  arrays/lists/nested structs/`[SerializeReference]`/`[NonSerialized]`, hierarchy parent, component
  roots, runtime & persistent cyclic `ScriptableObject` references)
- `findGuids.*`: `AssetDatabase.FindAssetGUIDs` (1- and 2-argument overloads compared against
  `AssetDatabase.FindAssets`)
- `metaAlias.*`: `AssetDatabase.GetTextMetaDataPathFromAssetPath` (obsolete method returning `null`)

## Usage

```bash
python3 tests/projects/collecthierarchydeps/run.py record --label a
python3 tests/projects/collecthierarchydeps/run.py record --label b
python3 tests/projects/collecthierarchydeps/run.py publish a b
python3 tests/projects/collecthierarchydeps/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical macOS batch captures.
Values compare exactly (tolerance 0).
