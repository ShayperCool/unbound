# Batch GameObject operations (`SetGameObjectsActive`, `InstantiateGameObjects`, and scene prefab wake order)

Unity 6000.0.71f1 parity probe for `GameObject.SetGameObjectsActive`,
`GameObject.InstantiateGameObjects`, and scene-loaded prefab instance wake guarantees. Recorded
twice on Linux with the Unity 6000.0.71f1 Editor (two byte-identical captures, 117 values).

## Unity 6000.0 contracts

- [GameObject.SetGameObjectsActive](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GameObject.SetGameObjectsActive.html):
  activates or deactivates the `GameObject`s addressed by instance IDs in a `NativeArray<int>` or
  `ReadOnlySpan<int>`.
- [GameObject.InstantiateGameObjects](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GameObject.InstantiateGameObjects.html):
  instantiates `count` copies of `sourceInstanceID` into `destinationScene`, writing the new
  `GameObject` and `Transform` instance IDs into `newInstanceIDs` and `newTransformInstanceIDs`.
- [Script Execution Order](https://docs.unity3d.com/6000.0/Documentation/Manual/script-execution-order.html):
  scripts with different configured execution orders run in that order; the order among scripts of
  the same execution order is unspecified ("you should never rely on this behavior").

## What `Assets/Scripts/BatchGoOpsProbe.cs` measures

### `GameObject.SetGameObjectsActive`
- Validation and threading: uninitialized `NativeArray<int>` throws `ArgumentException`
  (`NativeArray is uninitialized`, param `instanceIDs`); empty `NativeArray<int>` and empty
  `ReadOnlySpan<int>` return without a main-thread check; non-empty inputs off the main thread
  throw `UnityException` (`SetGameObjectsActive can only be called from the main thread.`).
- Batch traversal (`NativeArray<int>` and `ReadOnlySpan<int>`): skips `0`, unknown positive/negative
  IDs, component IDs (`Transform`, `MonoBehaviour`), destroyed IDs, and duplicates without logging
  an error; processes each target completely in input order before the next (including across
  separate trees with mixed `DefaultExecutionOrder`).
- State and nesting: already-active/inactive no-ops; child under inactive parent toggles
  `activeSelf` without callbacks; nested `[parent, child]` and `[child, parent]` pairs in the same
  batch; loaded prefab asset ID toggles `activeSelf` without callbacks.
- Reentrancy and mutation: callback mutating a later slot in the input array affects the later
  iteration; callback destroying a later target via `DestroyImmediate` runs its `OnDisable` with
  `activeSelf == false` and skips it when the loop reaches its slot; reentrant `SetActive` on the
  object currently transitioning updates `activeSelf`, logs
  `GameObject is already being activated or deactivated.`, and continues the rest of the batch.

### `GameObject.InstantiateGameObjects`
- Validation and threading: uninitialized `newInstanceIDs`/`newTransformInstanceIDs` throw
  `ArgumentException`; `count == 0` returns early even with non-empty arrays, leaving their
  contents untouched and skipping the main-thread check; negative `count` and length mismatches
  throw `ArgumentException` (`Size mismatch! Both arrays must already be the size of count.`);
  non-zero `count` off the main thread throws `UnityException`
  (`InstantiateGameObjects can only be called from the main thread.`).
- Invalid/non-`GameObject`/destroyed `sourceInstanceID`: zeroes all `count` slots of both arrays
  with no error and no created objects.
- Per-copy instantiation: clones one copy at a time, waking each copy's full hierarchy
  (`DefaultExecutionOrder`, then pre-order) before writing `newInstanceIDs[i]` and
  `newTransformInstanceIDs[i]` and before cloning copy `i + 1` (verified by `Awake` inspecting both
  arrays and by copy 0 calling deferred `Destroy(source)` so copy 1 clones the synchronously disabled
  component state).
- Pose, properties, and sources: parentless copies with source's local pose (not world pose of a
  transformed parent), layer, tag, runtime `hideFlags` vs cleared prefab asset `hideFlags`,
  per-copy internal component reference remapping, inactive children staying inactive, inactive
  sources producing inactive copies without callbacks, and active children under an inactive parent
  waking when cloned parentless.
- `destinationScene`: `default` and unloaded scenes fall back to the active scene resolved **per
  copy** (switching `SceneManager.SetActiveScene` during copy 0's `Awake` places copy 1 in the new
  active scene); an explicit loaded scene (including a non-active scene or `DontDestroyOnLoad`) is
  resolved once before the loop so all copies land in that scene even if copy 0 switches the active
  scene.
- Exceptions and aliasing: an exception in copy 0's `Awake` is logged, disables that script (running
  its `OnDisable`), lets sibling scripts and copy 1 proceed normally; passing the same
  `NativeArray<int>` for both output arrays leaves the `Transform` IDs.

### Scene prefab instances (`PrefabOrderA.unity` and `PrefabOrderB.unity`)
- Two scenes each holding three root instances (`PA`, `PB`, `PC`) of `BatchPrefab` with identical
  `PrefabInstance` fileIDs (`150000 < 200000 < 250000`) and root order plus a scene-own object.
- Verifies the documented and measured invariants: `DefaultExecutionOrder` is strictly monotonic
  across all instances and scene-own objects, prefab instance objects (negative IDs) wake before
  scene-own objects (positive IDs), each instance wakes internally in reverse pre-order within each
  execution order, and post-load toggle matches.
- In the Unity 6000.0.71f1 Editor capture (`diag.txt`), the three instances wake in the
  non-monotonic order `PC, PA, PB` (neither ascending nor descending fileID or root order),
  confirming that cross-instance order among equal-execution-order prefab instances is unspecified.

## Record and gate

```sh
python3 tests/projects/batchgoops/run.py record --label a
python3 tests/projects/batchgoops/run.py record --label b
python3 tests/projects/batchgoops/run.py publish a b
python3 tests/projects/batchgoops/run.py gate
```
