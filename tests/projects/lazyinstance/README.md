# LazyLoadReference<T> and instance ID parity controls

Unity 6000.0.71f1, Play mode (`Assets/Editor/LazyInstanceProbe.cs`).

Sections:
* `asyncSingle.*`: `SceneManager.LoadSceneAsync("Single", LoadSceneMode.Single)` with active and
  inactive file-loaded GameObjects and components, surviving `DontDestroyOnLoad` file-loaded and
  newly created objects, and unloaded scene objects becoming invalid/broken.
* `bundle.*`: `AssetBundle.LoadFromFile` on LZ4 bundles (`things` and `scene` from
  `tests/projects/assetbundles/Reference/bundles/lz4/`): the bundle object, loaded Material/Mesh/
  TextAsset/Texture2D/Prefab/Transform/child, instantiated clone, additive bundled scene objects,
  and `Unload(true)`.
* `saveNew.*`: saving newly created `ScriptableObject` (`AssetDatabase.CreateAsset`), sub-asset
  (`AssetDatabase.AddObjectToAsset` + `AssetDatabase.SaveAssets`), `Material` (`CreateAsset`), and
  `GameObject` (`PrefabUtility.SaveAsPrefabAsset`), checking ID preservation/sign, persistence, and
  `LazyLoadReference<T>` eligibility before and after saving.
* `yamlSave.*`: saving YAML assets holding a loaded broken external `LazyLoadReference<T>`
  (`{fileID, guid, type}`), a valid asset reference, a null reference, positive and negative
  script-assigned arbitrary nonzero `instanceID`s, a destroyed runtime `instanceID`, and a live
  non-persistent runtime `instanceID` (both re-saving an existing asset and creating a new asset
  that copies the broken reference).

```
python3 tests/projects/lazyinstance/run.py record --label native1
python3 tests/projects/lazyinstance/run.py record --label native2
python3 tests/projects/lazyinstance/run.py publish native1 native2
UNBOUND=<unbound> python3 tests/projects/lazyinstance/run.py gate
```

All values compare exactly.
