# Editor Built-in Menus, ObjectChangeEvents, Connection Callbacks, and VersionControl

The Unity 6000.0.71f1 reference (`Reference/unity-6000.0.71f1/values.jsonl`) contains 129 rows
(128 exact value rows plus completion) from two independent identical Linux Editor captures in
Play mode.

## Controls and scope

### A. Built-in `EditorApplication.ExecuteMenuItem` menus
- Existence and availability (`Menu.MenuItemExists`, `Menu.GetEnabled`) across built-in
  `GameObject/*`, `Edit/*`, `Assets/*`, and `File/*` paths, plus null/empty/unknown paths
  (`ExecuteMenuItem(null)` throws `NullReferenceException`).
- `GameObject/Create Empty` (naming, sibling uniqueness via `GameObjectUtility`, Undo group name,
  selection update).
- `GameObject/Create Empty Child` (parenting under active selection, inheriting parent layer, and
  root creation with null selection).
- `GameObject/Create Empty Parent` (empty selection, mismatched-parent refusal, and shared-parent
  siblings reparented under a new `GameObject` with Undo).
- `GameObject/3D Object/{Cube,Sphere,Capsule,Cylinder,Plane,Quad}`, `GameObject/Camera`, and
  `GameObject/Light/{Directional,Point,Spot,Area} Light` (component/collider/light configuration
  and selection).
- `Edit/Undo` and `Edit/Redo` (disabled when the Undo stack is empty; enabled and active after a
  recorded change and Undo).
- `Edit/{Select All,Deselect All,Duplicate,Delete}` (validating `true` and executing as no-ops when
  no Hierarchy/Project key window is open).
- `Edit/Pause` and `Edit/Step` (toggling `EditorApplication.isPaused` and firing
  `EditorApplication.pauseStateChanged`).
- `Assets/Refresh`, `File/Save` (firing `EditorApplication.fileMenuSaved`), and `File/Save Project`.
- Override precedence: a project `[MenuItem]` or dynamic `Menu.AddMenuItem` targeting an existing
  built-in path does not replace the built-in execute action; a project validator attaches when the
  built-in had none.
- Out of scope (remain outside the measured built-in registry): interactive GUI/dialog menus,
  window-opening commands, and other unmeasured built-in Editor commands.

### B. `ObjectChangeEvents` and `ObjectChangeEventStream`
- Typed payloads emitted from real scene/hierarchy/Undo mutations:
  - `CreateGameObjectHierarchy` (`Undo.RegisterCreatedObjectUndo`) and `Clone(Allocator.Persistent)`
    outliving the callback.
  - `ChangeGameObjectStructure` (`Undo.AddComponent`, `Undo.DestroyObjectImmediate` on a component).
  - `ChangeGameObjectParent` (root-to-child, child-to-root, and cross-scene
    `Undo.MoveGameObjectToScene`).
  - `ChangeChildrenOrder` (`Transform.SetSiblingIndex` on children) and `ChangeRootOrder` (root
    `SetSiblingIndex`).
  - `ChangeGameObjectOrComponentProperties` (`Undo.RecordObject` unchanged vs changed,
    `PerformUndo`/`PerformRedo`, and `Undo.RegisterCompleteObjectUndo` even without mutation).
  - `ChangeGameObjectStructureHierarchy` (`Undo.RegisterFullObjectHierarchyUndo`).
  - `CreateAssetObject` and `DestroyAssetObject` (`Undo.RegisterCreatedObjectUndo` and
    `Undo.DestroyObjectImmediate` on `ScriptableObject`), plus controls confirming
    `AssetDatabase.CreateAsset` / `AssetDatabase.DeleteAsset` do not emit stream events.
  - `DestroyGameObjectHierarchy` (with parent and at root).
- `ObjectChangeEventStream.Builder` roundtrip for all 11 supported event kinds, default stream
  length (`0`), and exact `IndexOutOfRangeException` / `InvalidOperationException` messages on
  out-of-range indices and wrong event-kind reads.

### C. `EditorConnection` and `PlayerConnection`
- Play-mode loopback control confirming `PlayerConnection` and `EditorConnection` remain
  disconnected without an attached external peer (`isConnected == false`,
  `ConnectedPlayers.Count == 0`, `TrySend == false`).
- `PlayerConnection.BlockUntilRecvMsg` timeout and `Guid.Empty` rejection.
- Direct invocation controls for `EditorConnection` (`ConnectedCallbackInternal`,
  `MessageCallbackInternal`, `DisconnectedCallback`) and `PlayerConnection`
  (`ConnectedCallbackInternal`, `MessageCallbackInternal`, `DisconnectedCallback`), plus default
  null checks on `connectionNative`.
- Out of scope: network-socket attached-peer transport (remains unsupported).

### D. `UnityEditor.VersionControl.Provider`, `Task`, and `ChangeSet`
- Offline/no-provider defaults and queries (`hasChangelistSupport`, `GetActiveConfigFields`,
  `GetAssetListFromSelection` on empty and selected assets, and all `*IsValid` queries).
- Offline task results and logged diagnostics for `Add`, `Delete`, `Move`, `Lock` (throws
  `UnityException`), `Revert`, `Submit`, `DiffHead`, `Resolve`, `Merge`, `ChangeSets`,
  `ChangeSetDescription`, `ChangeSetStatus`, `ChangeSetMove`, `DeleteChangeSets`, `Incoming`,
  `IncomingChangeSetAssets`, `UpdateSettings`, `Internal_WarningTask`, and `Internal_ErrorTask`.
- `Task` properties (`userIdentifier`, `secondsSpent`, `progressPct`, `progressMessage`,
  `SetCompletionAction`, `Dispose`), `Provider.preSubmitCallback` block/throw controls, and
  `ChangeSet` constructors.
- Out of scope: active external VCS providers (Perforce, Plastic SCM) remain explicitly unsupported
  (`NotSupportedException`).

## Running

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/editormenusevents/run.py gate
```
