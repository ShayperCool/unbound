# PrefabInstance Array Size and Element Override Probe

Measures how Unity 6000.0.71f1 applies `PrefabInstance` `m_Modifications` to serialized arrays
(`Vector3[]`, custom `[Serializable]` struct arrays, packed little-endian hex `ushort[]`/`int[]`
and `List<int>`, nested struct arrays, `[SerializeReference]` arrays, and built-in `LineRenderer`
`m_Positions`) across single-level instances and nested Prefab Variants.

## Cases (`Assets/Scenes/Probe.unity`, `Assets/Prefabs/BaseArray.prefab`, `Assets/Prefabs/VariantArray.prefab`)

- `InstSameSizeStaleOob`: `Array.size` equals the base array length with trailing out-of-bounds
  `Array.data[i]` entries (`i >= size`) on `Vector3[]`, packed-hex `ushort[]`, `LineRenderer.m_Positions`,
  and `managedReferences[rid]` arrays.
- `InstShrinkStaleOob`: `Array.size` shrinks arrays (including to `0`) with stale out-of-bounds
  `Array.data[i]` entries.
- `InstOobNoSize`: out-of-bounds `Array.data[i]` entries with no `Array.size` modification at all
  (on non-empty and empty YAML sequences and packed-hex arrays).
- `InstGrowOrderDataBeforeSize` / `InstGrowInOrderPartial`: growing arrays with `Array.data[i]`
  listed before vs. after `Array.size`, partial struct sub-field overrides (`.x` / `.id` only),
  and unoverridden newly grown elements (zero/default-initialized rather than copying the last element).
- `InstDuplicateSize`: multiple `Array.size` modifications for the same array in one
  `m_Modifications` list (last modification for a path wins without intermediate truncation).
- `InstNestedArrays`: nested arrays (`groups[i].points`) with inner `Array.size` and `Array.data[j]`
  listed before outer `Array.size`, plus out-of-bounds outer and inner indices.
- `InstVariantPlain` / `InstVariantChain`: Prefab Variant shrinking/growing arrays with stale
  out-of-bounds entries, followed by scene instance overrides.
- `InstNegativeSize`: negative `Array.size` values (ignored; base array length preserved).

## Usage

```bash
python3 tests/projects/prefabarrayoverride/run.py record --label run-a
python3 tests/projects/prefabarrayoverride/run.py record --label run-b
python3 tests/projects/prefabarrayoverride/run.py publish run-a run-b
python3 tests/projects/prefabarrayoverride/run.py gate
```
