# PrefabInstance `m_AddedComponents` Duplicate Unique Component Probe

Measures how Unity 6000.0.71f1 resolves duplicate `[DisallowMultipleComponent]` and unique native
components added by `PrefabInstance.m_AddedComponents` (single-level and nested Prefab Variants,
mid-list `insertIndex`, outer `m_RemovedComponents`) or serialized directly on a scene `GameObject`,
in both Play mode (`play`) and Edit mode (`edit`).

## Cases (`Assets/Scenes/Probe.unity`, `Assets/Prefabs/BasePrefab.prefab`, `Assets/Prefabs/VariantPrefab.prefab`)

- `InstAddedEnd`: `BasePrefab` instance with `m_AddedComponents` (`insertIndex: -1`) adding
  conflicting `DupDisallowed`, `DupDerivedB` (base `DupBase` has `[DisallowMultipleComponent]`),
  `Camera`, non-conflicting `DupAllowed`, and a child `DupDisallowed`.
- `InstAddedFront`: `m_AddedComponents` at `insertIndex: 0` (`DupDisallowed`).
- `InstAddedMid`: `m_AddedComponents` at `insertIndex: 3` replacing `DupDisallowed` (index 1, before `insertIndex`).
- `InstAddedMidAfter`: `m_AddedComponents` at `insertIndex: 2` replacing `Camera` (index 4, after `insertIndex`).
- `InstAddedMidNonConflict`: `m_AddedComponents` at `insertIndex: 2` adding non-conflicting `DupAllowed`.
- `InstAddedTwice`: two `DupDisallowed` entries in the same `m_AddedComponents` list.
- `InstRemovedAndAdded`: `m_RemovedComponents` removes base `DupDisallowed` and `m_AddedComponents` adds one.
- `DirectSceneDup`: direct scene `GameObject` with two `DupDisallowed` components (no prefab).
- `VarInstPlain`, `VarInstOuterAdd`, `VarInstOuterRemove`, `AssetVariant`: nested Prefab Variant
  replacing base `DupDisallowed` (with same-layer duplicate), plus outer scene add and outer
  `m_RemovedComponents` pruning the variant's replacing component.
- `stacked.*`: runtime `AddComponent<DupStackSubA>()` on `DupStackSubB` (stacked `[DisallowMultipleComponent]`).
- `reload.*`, `AssetVariant.logs`, `edit.open.logs`: captures all `LogType`s (including `LogType.Log`)
  via `Application.logMessageReceived`.
- `edit.*`: Edit-mode open, `PrefabUtility.GetAddedComponents`, `PrefabUtility.GetRemovedComponents`,
  `EditorSceneManager.SaveScene` (`m_RemovedComponents: []`), and `RevertPrefabInstance` + explicit
  `DestroyImmediate` + `SaveScene` (writes `{fileID: 100003}`).

## Commands

    python3 tests/projects/prefabdupcomp/run.py record --profile play --label A
    python3 tests/projects/prefabdupcomp/run.py record --profile play --label B
    python3 tests/projects/prefabdupcomp/run.py publish --profile play A B
    python3 tests/projects/prefabdupcomp/run.py record --profile edit --label EA
    python3 tests/projects/prefabdupcomp/run.py record --profile edit --label EB
    python3 tests/projects/prefabdupcomp/run.py publish --profile edit EA EB
    python3 tests/projects/prefabdupcomp/run.py gate
