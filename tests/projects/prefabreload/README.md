# prefabreload

Measures dependent prefab reload in Unity 6000.0.71f1 (Edit mode, batch mode, no graphics) when a
nested or base prefab asset is saved (`PrefabUtility.SavePrefabAsset` / `AssetDatabase.SaveAssets`).

Covers (13 values):
- Plain outer prefab (`Outer`) with its own saved child (`OwnChild`) and a nested `Base` instance:
  unsaved root Transform edits, unsaved `OwnChild` edits, and unsaved components added to root or
  nested child revert / are destroyed on `Base` save; saved overrides are preserved; new `Base`
  values propagate; `InstanceID`s (root, `OwnChild`, nested root, nested `BoxCollider`) are
  preserved; dirty flags clear; live scene instances (`sceneOuter`) update while keeping their own
  scene overrides; and subsequent edits + `SaveAssets()` / `SavePrefabAsset()` succeed.
- Variant and grand-variant chains (`Base -> Var1 -> GrandVar`) plus a live scene instance of `Var1`
  preserving multi-level overrides, reverting unsaved edits + added components, and propagating
  `Base` changes (`size.x` and `localPosition.x`) to `sceneVar1` even when `Var1` had simultaneous
  unsaved edits on those same stripped properties.
- Nested prefab with `m_RemovedGameObjects` (`OuterRem`) preserving the removed child across reload
  and remaining saveable afterwards.
- Diamond dependency (`Top -> Left, Right -> Base`) propagating a single base save through both arms.
- Structural changes in `Base` (removing `Sub`, adding `Extra`, and reparenting child `MoveX` from
  earlier sibling `HolderA` to later sibling `HolderB`): `Outer`, `Var1`, `GrandVar`, and live scene
  instances destroy `Sub`, gain `Extra`, and move `MoveX` to `HolderB` while preserving `MoveX`'s
  `InstanceID`.
