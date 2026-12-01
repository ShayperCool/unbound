# prefabdirtyapi

Measures object dirtiness (`EditorUtility.IsDirty`, `EditorUtility.GetDirtyCount`, `EditorUtility.ClearDirty`)
and prefab saving when engine component, `GameObject`, `RectTransform`, and `Transform` properties are
set through their C# APIs on prefab assets and clean-scene objects in Unity 6000.0.71f1 (Edit mode,
batch mode, no graphics).

Covers (74 values):
- Value-change-gated immediate dirtying: `BoxCollider` (`size`, `center`, `isTrigger`, `enabled`),
  `SphereCollider` (`radius`, `center`), `CapsuleCollider` (`height`, `radius`, `center`, `direction`),
  `Rigidbody` (`mass`, `useGravity`, `isKinematic`, `linearDamping`, `angularDamping`),
  `MeshRenderer.enabled`, `Light.enabled`, `Camera` (`fieldOfView`, `nearClipPlane`, `farClipPlane`,
  `orthographicSize`, `depth`, `enabled`), `AudioSource` (`volume`, `pitch`, `loop`, `mute`, `enabled`),
  `GameObject` (`layer`, `SetActive`), `RectTransform` (`sizeDelta`, `anchorMin`, `anchorMax`, `pivot`,
  `anchoredPosition` +1 immediate + 1 coalesced deferred, consecutive `anchoredPosition` +3,
  `offsetMin` +3, `offsetMax` +3, `SetInsetAndSizeFromParentEdge` +5,
  `SetSizeWithCurrentAnchors` +1, `anchoredPosition3D` same/XY/XYZ/Z-only, `1e-6` small-delta epsilon),
  clamped-same checks (`AudioSource.volume`, `AudioSource.pitch`, `Camera.fieldOfView`,
  `Rigidbody.mass`), plus saving a prefab changed solely through `BoxCollider.size` via `SaveAssets`.
- Unconditional immediate dirtying: `MeshRenderer.receiveShadows`, `Light` (`intensity`, `range`,
  `color`), `GameObject` (`tag`, `isStatic`), `GameObjectUtility.SetStaticEditorFlags`.
- `Transform` (and `RectTransform.localPosition` / Z-only `anchoredPosition3D`) deferred dirtying:
  not dirty immediately on `IsDirty`, same-value stays clean (including `RectTransform.localPosition`
  after `anchoredPosition`), flushed per-object by `GetDirtyCount(tr)` (not `GetDirtyCount(other)`),
  `SetDirty` followed by `GetDirtyCount`/`ImportAsset`, cancelled by `ClearDirty`, unaffected by
  no-op saves/refreshes, flushed by `ImportAsset` and changed-file saves (`SaveAssetIfDirty`,
  `SavePrefabAsset`, `SaveAssets` two-pass write), and flushed once.
- `Transform.SetParent` immediate dirtying on child and parent.
- Clean-scene object control: component and Transform setters dirty the object without marking
  `Scene.isDirty`.
