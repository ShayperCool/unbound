# serializedarray

Parity probe for `SerializedProperty` `.Array` container depth, type, path, `arrayElementType`, `isArray`, `isFixedBuffer`, `Next`/`NextVisible` traversal, `FindPropertyRelative`, array mutations, and multi-object `minArraySize` on Unity 6000.0.71f1.

## Documented Unity 6000.0 contracts

Checked against the Unity 6000.0 Scripting API:

- [`SerializedProperty.isArray`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty-isArray.html): true for arrays, `List<T>`, and strings (which Unity represents as character arrays).
- [`SerializedProperty.arrayElementType`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty-arrayElementType.html): type name of the elements of an array property.
- [`SerializedProperty.depth`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty-depth.html): nesting depth of the property.
- [`SerializedProperty.isFixedBuffer`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty-isFixedBuffer.html): whether the property represents a C# `fixed` buffer.
- [`SerializedProperty.Next`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty.Next.html) / [`SerializedProperty.NextVisible`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty.NextVisible.html): depth-first traversal of all properties vs inspector-visible properties.
- [`SerializedProperty.FindPropertyRelative`](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SerializedProperty.FindPropertyRelative.html): relative lookup including `Array`, `Array.size`, and `Array.data[i]`.

## Measured behaviour and discriminating controls

Recorded in `Reference/unity-6000.0.71f1/values.jsonl` (verified byte-identical across two independent Unity 6000.0.71f1 Editor captures):

1. **`.Array` container depth & APIs**: `.Array` has the same `depth` as its parent field (`d`), so `.Array.size` and `.Array.data[i]` have `depth == d + 1` (and nested arrays shift by one per level). `.Array` itself reports `isArray == true`, `arraySize`, `minArraySize`, `arrayElementType`, `GetArrayElementAtIndex`, `FindPropertyRelative("size")` / `FindPropertyRelative("data[0]")`, `GetEnumerator()`, and supports `arraySize = n`, `InsertArrayElementAtIndex`, `DeleteArrayElementAtIndex`, and `MoveArrayElement`.
2. **`.Array.size`**: `type == "ArraySize"`, `propertyType == ArraySize`, `numericType == Int32`, `depth == d + 1`, and `arrayElementType` returns the owning array's element type.
3. **Collection & element `type` / `arrayElementType`**:
   - Primitive, `string`, `Object` reference, built-in value (`Vector3`, `RenderingLayerMask`, `SphericalHarmonicsL2`, `AnimationCurve`, `Gradient`), and native (`m_Component`, `m_Children`, `m_Materials`, `m_ScriptableObjects`) collections report `type == "vector"`; `Material.m_SavedProperties.m_Floats` reports `type == "map"`, `arrayElementType == "pair"`.
   - Managed `[Serializable]` struct/class and `[SerializeReference]` collections report `type == ElementType.Name`. `[SerializeReference]` collections report `arrayElementType == "managedReference<>"`; null elements report `type == "managedReference<>"`, `hasChildren == true`, `hasVisibleChildren == false`, and `Next(true)` skips past them.
   - Primitive script fields/elements use C# primitive names (`byte`, `sbyte`, `short`, `ushort`, `int`, `uint`, `long`, `ulong`, `bool`, `char`, `float`, `double`); `char` reports `numericType == Unknown`.
4. **Strings as UTF-8 `char` arrays**: `string` fields (ASCII, multi-byte UTF-8, empty, hidden) expose `.Array`, `.Array.size` (`type == "ArraySize"`), and `.Array.data[i]` (`type == "char"`, `propertyType == Integer`, `numericType == Unknown`, signed byte `intValue`), with `arraySize` / `minArraySize` reporting UTF-8 byte counts, `hasChildren == true`, `hasVisibleChildren == false`, and `stringValue` writes updating `.Array` immediately.
5. **Object references & hidden arrays**: `PPtr` elements expose hidden `m_FileID` (`int`) and `m_PathID` (`long`) children (`hasChildren == true`, `hasVisibleChildren == false`). Hidden arrays (`[HideInInspector]`, `GameObject.m_Component`, `Transform.m_Children`) propagate hidden visibility to `.Array`, `.Array.size`, and elements so `hasVisibleChildren == false` and `NextVisible` skips them.
6. **Multi-object editing**: `arraySize` and `minArraySize` return the minimum size across targets on the array field, `.Array`, `string`, and `string.Array`.

## Scope and unmeasured boundaries

- Gated under `Compat.SerializedPropertyArrayMeasured` (`6000.0` family). Unmeasured Unity release families retain the previous Unbound behaviour (tested under `TestRelease.Unmeasured()`).
- `isFixedBuffer` is measured as `false` for non-fixed-buffer properties; C# `fixed` buffer serialization remains unmeasured/unsupported.
- `AnimationCurve` and `Gradient` array elements are verified for their own descriptors (`hasChildren == true`, `hasVisibleChildren == false`); their internal curve/key hidden child trees are not walked by this probe.

## Running

```bash
python3 tests/projects/serializedarray/run.py gate
```
