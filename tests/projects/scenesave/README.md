# Scene and asset saves

What Unbound writes into a project when editor code saves, compared byte for byte with the files
the Unity 6000.0.71f1 Editor writes (`Reference/unity-6000.0.71f1/`, recorded in the macOS Editor:
none of this depends on the OS or the graphics device). Each case runs the probe's tests with the
Unity Test Framework (unmodified) on a fresh copy of the project, in the Editor
(`-runTests`) or in Unbound (`unbound test`), and keeps the rows the tests log and every project
file the run added, changed or removed.

- `edit` (Edit Mode, `SaveEditTests`): a scene edited by script (transforms, script fields of every
  value kind in `Kinds`, a [SerializeReference] graph in `Graph`, a renamed and deactivated
  GameObject, a disabled renderer, a resized collider, a light's intensity, a new GameObject with a
  script and a collider, a prefab instance moved, its script changed without and with
  `PrefabUtility.RecordPrefabInstancePropertyModifications`, a component added to it) and saved
  as a copy, in place and to a new path; a second scene saved by `SaveOpenScenes` and
  `SaveScenes` before and after `MarkSceneDirty`, and asked about by
  `SaveCurrentModifiedScenesIfUserWantsTo`; a new scene with the default objects saved; a prefab
  made by `SaveAsPrefabAsset`, a prefab edited through `LoadPrefabContents`, an instance applied
  with `ApplyPrefabInstance`; ScriptableObject and material assets edited with and without
  `EditorUtility.SetDirty`, saved by `AssetDatabase.SaveAssets` or left for the Editor's exit.
- `prefab-api` (Edit Mode, `PrefabApiTests`): the stage and scene queries (current, main and an
  object's stage, scene culling masks, preview scenes, placing a GameObject in the current stage),
  an instance's prefab root, the instances of a prefab, an instance's property modifications and
  object overrides; SetPropertyModifications, ApplyPrefabInstance, ConvertToPrefabInstance and the
  obsolete CreatePrefab and ReplacePrefab with the prefabInstanceUpdated callbacks they raise;
  Undo.postprocessModifications on a recorded SerializedObject apply (handlers run when Undo's
  records are flushed, after the values are applied; a filtering or throwing handler changes no
  value, a throwing one is logged), and a SerializedObject's native pointer before and after
  Dispose.
- `prefab-writes` (Edit Mode, `PrefabWriteTests`): one override at a time on an instance, with
  the prefabInstanceUpdated calls, the ObjectChangeEvents of the next Editor update and the log
  messages of each step: ApplyPropertyOverride (then undone and redone), RevertPropertyOverride,
  ApplyAddedComponent and RevertAddedComponent, a removed component reverted and applied,
  ApplyAddedGameObject and RevertAddedGameObject, ObjectOverride.Apply and Revert,
  RevertPrefabInstance, SavePrefabAsset of an edited asset; the writes that make new prefabs
  (SaveAsPrefabAsset of an instance, which makes a variant, and of a prefab's contents to a new
  path, SaveAsPrefabAssetAndConnect), their argument errors, a prefab's contents saved in place;
  EditorSceneManager.ReloadScene of a dirty, a clean, an unsaved and an invalid scene.
- `create-assets` (Edit Mode, `CreateAssetTests`): assets made of objects created by script with
  `AssetDatabase.CreateAsset` (materials of two built-in shaders, one edited in every field a file
  has, with keywords, tags, a disabled pass, a texture and properties its shader does not declare,
  a copy of a material asset, one saved as `.asset`; a mesh, an animation clip, a physics material
  and a texture), a material edited and saved by `SaveAssets`, materials added by
  `AddObjectToAsset` to a material asset and to a ScriptableObject asset; `SaveAsPrefabAssetAndConnect`
  of a GameObject named otherwise than the file and of one referencing a scene object outside its
  hierarchy, with the new scene they are in saved. Recorded in the Linux Editor (batch mode, no
  graphics: two identical captures). The texture `Assets/Textures/Probe.png` is a committed asset.
- `engine-assets` (Edit Mode, `EngineAssetTests`): meshes (every common channel, two submeshes and
  32-bit indices; blend shapes; bone weights and bind poses; a two-stream half-float layout;
  lines; meshes that differ in one trait each, showing which keep their vertex and index data),
  animation clips (rotation, scale, script, GameObject and object reference curves, an
  event, clip settings; a legacy clip) and textures (mipmaps and sampler settings, a linear float
  format, Alpha8) made assets by `CreateAsset`, then a mesh and a texture changed and saved.
- `prefab-nested` (Edit Mode, `NestedPrefabTests`): a new prefab holding an instance with
  overrides, an added component and an added GameObject; `SaveAsPrefabAssetAndConnect` of a
  hierarchy holding an instance; a variant of an instance with an added component, an added
  GameObject and a removed component, and a variant of that variant; their scene saved.
- `settings-writes` (Edit Mode, `SettingsWriteTests`): `EditorBuildSettings` config objects,
  `PlayerSettings.SetPreloadedAssets`, rendering layer names and tags and layers through the
  TagManager's SerializedObject: each file right after the calls, after `SaveAssets` and at exit.
  The last three cases were recorded in the Linux Editor (batch mode, no graphics: two identical
  captures each).
- `settings-persistence` (Edit Mode, `SettingsPersistenceTests`) and `settings-persistence-play`
  (Play Mode, `SettingsPersistencePlayTests`): `VersionControlSettings.mode` (accepted modes vs
  ignored values, `EditorSettings.externalVersionControl`, `SerializedObject`), `EditorSettings`
  cached properties (`enterPlayModeOptionsEnabled`, `enterPlayModeOptions`,
  `forceAssetUnloadAndGCOnSceneLoad`, `SerializedObject`), and `PlayerSettings` (`runInBackground`
  shared with `Application.runInBackground`, `defaultScreenWidth`, `defaultScreenHeight` including
  `0`/`-10`, `allowUnsafeCode`, `stripEngineCode`, `SerializedObject`): each file before and after
  `SaveAssets` and at exit (in Play mode `SaveAssets` writes nothing, while leaving Play mode and
  exiting persists `EditorSettings.asset` and `VersionControlSettings.asset` but not
  `ProjectSettings.asset`). Recorded in the macOS Editor (batch mode, no graphics: two identical
  captures).
- `build-identity` (Edit Mode, `BuildIdentityTests.Persist`) records per-target identifiers, the
  active and obsolete properties, and the identifier reported by `Application` when switching the
  Standalone subtarget. It also records the bundle version, Android version code and iOS build
  number. It checks the file before each `SaveAssets` call, after the saves, and after the last
  changes are left for Editor exit. Both Linux Editor captures wrote only
  `ProjectSettings/ProjectSettings.asset` and agreed byte for byte, with LF line endings.
- `build-identity-defaults` (Edit Mode, `BuildIdentityTests.DefaultsAndPunctuation`) seeds
  `ProjectSettings.asset` with a spaced `productName` (`My project`) and an explicitly empty
  `Server` entry, then records startup default identifiers across 15 named build targets,
  `Application.identifier` before and after switching the Standalone subtarget to `Server` and
  back, dynamic refresh of `PlayerSettings.applicationIdentifier` and `Application.identifier`
  after changing `PlayerSettings.companyName` with spaces, underscores and non-ASCII characters,
  and per-target normalization of spaces, punctuation and UTF-8 characters across all 15 targets.
  Both Linux Editor captures wrote only `ProjectSettings/ProjectSettings.asset` and agreed byte
  for byte, with LF line endings.
- `mesh-bounds` (Edit Mode, `MeshBoundsTests`): a mesh's bounds and each sub-mesh's bounds and
  vertex range after each of its setters (vertices of the same and another count, `SetVertices`
  with and without `DontRecalculateBounds`, `SetVertexBufferData`, triangles, `SetTriangles` and
  `SetIndices` with and without `calculateBounds`, `SetSubMesh`, assigned bounds, `Clear`,
  `UploadMeshData`) and for half-float positions. Rows only.
- `native-saves` (Edit Mode, `NativeSaveTests`): assets read from their files (`Assets/Native`: a
  mesh, a texture, a physics material, an animation clip, a model's mesh and an untouched mesh)
  changed through their APIs, with their dirty flags, then `SaveAssets`: which files it writes and
  what the save logs. The last two cases were recorded in the Linux Editor (batch mode, no
  graphics: two identical captures each).
- `clip-assets` (Edit Mode, `ClipAssetTests`): animation clips made by script and made assets by
  `CreateAsset`, each with another set of curves: kinds set out of order on several paths, constant
  and changing curves, vector components with other key times or missing, Euler angles, material,
  blend shape, sorting order and other classes' curves, object reference curves, curves set through
  `AnimationUtility.SetEditorCurve`, material properties, clip settings or events set after `SetCurve`, an empty clip;
  each with the curve bindings `AnimationUtility` lists. Recorded in the Linux Editor (batch mode,
  no graphics: two identical captures).
- `controller-assets` (Edit Mode, `ControllerAssetTests`): animator controllers made through the
  Editor's controller API: the file `CreateAnimatorControllerAtPath` writes at once, the file after
  edits (parameters, a second layer, states with clips, the default state, transitions with
  conditions from a state, Any State and Entry and to Exit, three sub-state machines made and given
  transitions in different orders, a blend tree, a synced layer overriding a motion)
  before and after `SaveAssets`, and a controller made with a clip. Recorded in the Linux Editor
  (batch mode, no graphics: two identical captures).
- `controller-additions` (Edit Mode, `ControllerAdditionTests`): an animator controller read from its
  file (`Assets/Existing/Basic.controller`, a copy of the file `controller-assets` records the Editor
  writing) given a parameter, a second layer, a state with a transition from its default state, a
  sub-state machine with a state and a blend tree state, which the controller API adds to the asset
  with `AssetDatabase.AddObjectToAsset`: whether they are sub-assets and dirty, the objects the file
  holds, and the file before and after `SaveAssets`. Recorded in the macOS Editor (batch mode, no
  graphics: two identical captures; the file does not depend on the OS).
- `modification-timing` (Edit Mode, `ModificationTimingTests`): when a prefab instance's property
  modifications (`PrefabUtility.GetPropertyModifications`) take a change made by script: a
  Transform's position and a script field set directly, then after a frame, after
  `RecordPrefabInstancePropertyModifications` (also before any frame), after `EditorUtility.SetDirty`, after
  `Undo.RecordObject` before the change (then `Undo.FlushUndoRecordObjects`), through a
  `SerializedObject`, and around a scene save. Recorded in the Linux Editor (batch mode, no
  graphics: two identical captures).
- `scene-api-rest` (Edit Mode, `SceneApiRestTests`): a preview scene made and closed
  (`EditorSceneManager.NewPreviewScene`, `ClosePreviewScene`: no name or path, loaded, not counted
  by `SceneManager.sceneCount`, not active; closing destroys its objects, a closed one closes
  `false`, a scene that is no preview scene throws ArgumentException), a prefab edited through
  `PrefabUtility.EditPrefabContentsScope` (its contents scene is a preview scene named after the
  prefab with the prefab's path; the file after the scope), a `SerializedObject`'s internal
  `targetObjectsCount`, the internal `Undo.GetRecords` before and after an undo, and the
  `PrefabStage.prefabSaving` and `PrefabUtility.allowRecordingPrefabPropertyOverridesFor` events
  subscribed (when they are raised is not measured). Recorded in the Linux Editor (batch mode, no
  graphics: two captures that agree).
- `build-scenes` (Edit Mode, `BuildSceneTests`): `EditorBuildSettingsScene`'s constructors (a path
  with back slashes, a missing path, a GUID, an unknown GUID, null), its `path` setter,
  `GetActiveSceneList` and `CompareTo`; `EditorBuildSettings.scenes` set to scenes made from a path, a
  missing path, a stale path with a known GUID and a GUID alone, then the same list again, a list
  with a null entry, null, an empty list, `globalScenes` set and `UseParallelAssetBundleBuilding`
  set: after each, `sceneListChanged`'s count, the file's hash, both getters, the build indices
  `SceneManager`/`SceneUtility` answer, and the file after `SaveAssets`; the scenes given and the
  scenes returned changed afterwards; a list left for the Editor's exit; an untitled scene saved
  without a path by `SaveScene`, `SaveScenes` and `SaveOpenScenes`. `run.py` starts this case from
  an `EditorBuildSettings.asset` listing `Base.unity` under a stale path (`Assets/Old/Moved.unity`)
  and the test sets that list again (`stale.*`). Recorded in the macOS Editor (batch mode, no
  graphics: two identical captures; nothing depends on the OS).
- `build-index-edit` (Edit Mode, `BuildIndexTests`) and `build-index-play` (Play Mode,
  `BuildIndexPlayTests`): the build indices of a list `run.py` seeds (Second disabled, Base, a
  missing scene, Second under a stale path, Base disabled, `Assets/Scenes/Deep/Third.unity`, a copy
  of Second the run adds; Base again for Play mode): `sceneCountInBuildSettings`,
  `GetScenePathByBuildIndex`, `GetBuildIndexByScenePath` and `CanStreamedLevelBeLoaded` with paths,
  other spellings and names, `GetSceneByBuildIndex`, the build index of scenes the Editor opens, of
  a new scene and, after the list is set to others, of the open scenes and of scenes opened again;
  in Play mode, with the Test Framework's scene open as Play mode starts, the scenes `LoadScene`
  loads by each index and by names, the index of a scene `LoadSceneInPlayMode` loads, and all of
  it after `EditorBuildSettings.scenes` is set in Play mode. Recorded in the macOS Editor (batch
  mode, no graphics: two identical captures; nothing depends on the OS).
- `label-metas` (Edit Mode, `LabelMetaTests`): `run.py` adds `Assets/Labels` with assets of fifteen
  kinds (a texture, text and JSON files, a material, a prefab, a scene, a sound, a folder, a shader,
  a style sheet, a physics material, an animation clip, an animator controller, a ScriptableObject
  asset, a file of an extension no importer claims) whose `.meta` holds the GUID alone, and two
  textures whose current-version TextureImporter section lacks some settings and the Standalone
  platform: each `.meta` as the project opens, after `SetLabels` and after `ClearLabels`, and the
  textures' after `SaveAndReimport` of a setting the section has and of one it lacks. Recorded in
  the macOS Editor (batch mode, no graphics, the Android module installed: two identical captures).
  The GUID-only texture's `.meta`, written by its importer, lists the installation's platform
  modules: the gate leaves out of it (and its snapshots), on both sides, the entries of the modules
  only one of the recording and the gating installations has (the run's from `unbound info`,
  `tests/texture_platforms.py`); the rest, and every other file, is compared byte for byte.
- `refresh-changes` (Edit Mode, `RefreshChangeTests`): files of imported assets changed on disk
  during the session, then `AssetDatabase.Refresh`: a file only touched, a text file, a YAML asset,
  an image and an importer setting in the image's `.meta`, a material a scene object uses (the scene
  saved after), a UI Toolkit document; a change left without Refresh; a changed file imported by
  `ImportAsset`. Each step logs the `OnPostprocessAllAssets` calls and what the
  objects loaded before answer (content, alive, equal to a new load, instance id). Recorded in the
  macOS Editor (batch mode, no graphics: two identical captures).
- `prefab-dirty-saves` (Edit Mode, `PrefabDirtySaveTests`): `run.py` adds `Assets/PrefabSaves` with
  copies of `Thing.prefab` (each its own GUID); the test changes them through their objects: fields
  set through the API and directly, with and without `EditorUtility.SetDirty`, a root marked dirty
  with nothing changed, a component added and a GameObject parented under the root, variants of
  one made in the session and changed (the script marked dirty, the root alone, or saved by
  `SavePrefabAsset` with nothing marked); then `SaveAssetIfDirty` of one, `SaveAssets` (twice), and
  one prefab left dirty for the Editor's exit. Then the dependents of a saved prefab, read after the
  save and written by a later `SaveAssets`: a variant and a nesting prefab made in the session, a
  variant of a variant (`run.py` seeds the chain; only the last one is loaded), a prefab nesting a
  prefab both directly and through its variant, a variant with an override written in the session,
  a nested instance with a component added and not saved, and a variant and a nesting prefab (its
  root changed and not saved) after the saved prefab gained a component. Each step logs the
  objects' dirty flags and values; the files are snapshotted after the saves and kept as the run
  leaves them. Recorded in the Linux Editor (batch mode, no graphics: two identical captures).
- `generic-refs` (Edit Mode, `GenericRefTests`): a scriptable object whose [SerializeReference] fields
  hold objects of generic classes (`Box<int>`, `Pair<string, Vector3>`, `Box<Box<float>>`,
  `Box<List<int>>`, a namespaced `Tagged<Circle>`, one shared, one added later) made an asset by
  `CreateAsset`, then changed and saved by `SaveAssets`. Recorded in the macOS Editor (batch mode, no
  graphics: two captures that agree; nothing depends on the OS).
- `play-nosave`, `play-save` (Play Mode, `SavePlayTests.NoSave` and `.Save`, each alone): assets
  edited in Play mode, left unsaved or saved by `AssetDatabase.SaveAssets` there; scene saves and
  `MarkSceneDirty` in Play mode.

Measured: `SaveScene` writes whether or not the scene is dirty, `SaveScenes` and
`SaveOpenScenes` only dirty scenes; script edits dirty no scene; in Play mode scene saves and
`MarkSceneDirty` throw; the modified-scenes dialog is cancelled with the batch-mode assertion and
answers false; an untitled scene saved without a path cancels the save panel with the batch-mode
assertion and is not saved. A set scene list is copied, each scene's path taken from its GUID when
the project has that asset, null taken as empty, a null entry refused; `sceneListChanged` follows a
change of the list only, not `globalScenes`; the getters return copies; a stale path read from the
file answers its GUID's current path (also in the build indices), and the same list set again
changes nothing, the file keeping the stale path; the file is written by `SaveAssets` and at exit.
In Edit mode the count, a build index's path, `CanStreamedLevelBeLoaded(int)` and the range
`GetSceneByBuildIndex` accepts are the whole list's, disabled and missing scenes included, while a
scene's build index (`GetBuildIndexByScenePath`, `Scene.buildIndex`) is its first place among the
enabled entries, found by its path in any case only, and follows a new list at once, also for the
open scenes; `CanStreamedLevelBeLoaded(string)` is false. Play mode's list is fixed as Play mode
starts: the enabled entries whose scene exists (repeats kept), then the open scenes it lacks; a
list set in Play mode does not change it. There a scene answers to its path, its file name and
the path the build settings window shows (`Scenes/Deep/Third`), in any case, not to other parts of
its path, and a scene `LoadSceneInPlayMode` loads has build index -1. A new untitled scene has -1. A scene's documents are ordered by file id (settings first, SceneRoots last); a
prefab's by GameObject (GameObjects by file id, each followed by its components in component
order). Numbers are written with their shortest digits, with an exponent once the decimal exponent
reaches the type's precision (9 for floats, 17 for doubles) or falls below its negation; integer,
boolean and enum arrays as hex strings, float and double arrays as sequences; strings as libyaml
writes them without Unicode (escaped), plain text wrapped past column 80. Material edits dirty the
asset, script field edits do not; `SaveAssets` writes dirty assets in Edit and Play mode, the
Editor's exit writes those still dirty. A prefab instance records its engine components' changes
as modifications (ordered by target file id) and a script's only once recorded. A scene saved to a
new path is imported as the Editor imports a new file (tests/projects/projectwrites): its `.meta`
is the DefaultImporter's; in a release family without measured `.meta` files Unbound writes the
scene, warns and writes no `.meta`.

The Editor gives new objects random file ids (per session), new managed references ids from its
clock and new assets random GUIDs, and the Test Framework names its Play Mode scene with a GUID: two
Editor captures differ exactly there. The comparison (`scenesave_compare.py`) therefore maps those
ids before comparing bytes (a reference into an asset the run created by that asset's GUID and file
ids), and compares rows holding file hashes by which rows share a hash.
Everything else is exact. Differences named in `Reference/unity-6000.0.71f1/known-gaps.json`
(exact values, each with its reason) are queued; any other difference fails.

`defaults.unity` is the Editor's document for each built-in component class as a new component
(`-executeMethod ProbeSetup.Defaults`, one GameObject per class, named after it): Unbound starts a
new object's document from it.

Record (the Editor's two captures must compare identical; publish one):

    python3 tests/projects/scenesave/run.py editor --out <dir A>
    python3 tests/projects/scenesave/run.py editor --out <dir B>
    python3 tests/projects/scenesave/run.py compare <dir A> <dir B>
    SCENESAVE_DEFAULTS=<file> <Unity> -batchmode -nographics -projectPath tests/projects/scenesave \
        -executeMethod ProbeSetup.Defaults -quit

Check Unbound: `python3 tests/projects/scenesave/run.py gate --release 6000.0.71f1`.

The probe's own files were authored once by `-executeMethod ProbeSetup.Create`.
