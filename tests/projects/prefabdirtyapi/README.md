# prefabdirtyapi

Measures object dirtiness (`EditorUtility.IsDirty`, `EditorUtility.GetDirtyCount`, `EditorUtility.ClearDirty`)
and prefab saving when engine component, `GameObject`, `RectTransform`, and `Transform` properties are
set through their C# APIs on prefab assets and clean-scene objects in Unity 6000.0.71f1 (Edit mode,
batch mode, no graphics).

Covers:
- Value-change-gated immediate dirtying: `BoxCollider` (`size`, `center`, `isTrigger`, `enabled`),
  `SphereCollider` (`radius`, `center`), `CapsuleCollider` (`height`, `radius`, `center`, `direction`),
  `Rigidbody` (`mass`, `useGravity`, `isKinematic`, `linearDamping`, `angularDamping`),
  `MeshRenderer.enabled`, `Light.enabled`, `Camera` (`fieldOfView`, `nearClipPlane`, `farClipPlane`,
  `orthographicSize`, `depth`, `enabled`), `AudioSource` (`volume`, `pitch`, `loop`, `mute`, `enabled`),
  `GameObject` (`layer`, `SetActive`), `RectTransform` (`anchoredPosition`, `sizeDelta`, `anchorMin`,
  `anchorMax`, `pivot`), plus saving a prefab changed solely through `BoxCollider.size` via `SaveAssets`.
- Unconditional immediate dirtying: `MeshRenderer.receiveShadows`, `Light` (`intensity`, `range`,
  `color`), `GameObject` (`tag`, `isStatic`).
- `Transform` (and `RectTransform.localPosition`) deferred dirtying: not dirty immediately on
  `IsDirty`, flushed per-object by `GetDirtyCount(tr)` (not `GetDirtyCount(other)`), cancelled by
  `ClearDirty`, unaffected by no-op saves/refreshes, flushed by `ImportAsset` and changed-file saves
  (`SaveAssetIfDirty`, `SavePrefabAsset`, `SaveAssets` two-pass write), and flushed once.
- Clean-scene object control: component and Transform setters dirty the object without marking
  `Scene.isDirty`.
