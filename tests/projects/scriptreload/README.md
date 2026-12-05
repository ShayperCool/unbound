# EditorUtility.RequestScriptReload and InternalEditorUtility.IsScriptReloadRequested

Unity 6000.0.71f1, Play mode (`Assets/Editor/ScriptReloadProbe.cs`). The canonical
`Reference/unity-6000.0.71f1/values.jsonl` was published from two byte-identical Unity 6000.0.71f1
Editor captures (`sr-r1`, `sr-r2`). Documented contract:
[EditorUtility.RequestScriptReload](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/EditorUtility.RequestScriptReload.html)
and [EditorApplication.LockReloadAssemblies](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/EditorApplication.LockReloadAssemblies.html).

## Controls

* Initial state (`initial.*`): `IsScriptReloadRequested()` is `false`, `CanReloadAssemblies()` is `true`.
* Worker-thread enforcement (`worker.*`): both `EditorUtility.RequestScriptReload()` and
  `InternalEditorUtility.IsScriptReloadRequested()` throw `UnityException` off the main thread
  without setting the reload flag.
* Round 1 (`EditorUtility.RequestScriptReload()`): sets `IsScriptReloadRequested()` to `true`
  immediately without raising `beforeAssemblyReload` synchronously or starting compilation;
  reloads assemblies (`beforeAssemblyReload`, `initializeOnLoad`, `didReloadScripts`,
  `afterAssemblyReload`) with zero compilation events, clearing the flag after reload.
* Round 2 (`InternalEditorUtility.RequestScriptReload()`): deprecated alias behaves identically.
* Round 3 (nested `EditorApplication.LockReloadAssemblies()`): two nested locks defer the reload
  and keep `IsScriptReloadRequested()` `true`; the first `UnlockReloadAssemblies()` keeps the
  reload locked; the second `UnlockReloadAssemblies()` restores `CanReloadAssemblies() == true`
  without synchronously firing `beforeAssemblyReload`, and the reload occurs on the next tick.
* Round 4 (`AssetDatabase.StartAssetEditing()`): a reload tick while asset editing is active
  clears `IsScriptReloadRequested()` to `false`, logs Unity's error, and skips reloading (even
  after `AssetDatabase.StopAssetEditing()`).
* Round 5 (`EditorUtility.RequestScriptReload()` + `CompilationPipeline.RequestScriptCompilation()`):
  compilation runs and performs a single reload (`reloadCount == 1`), clearing the standalone
  reload flag.

## Known residuals

`residuals.json` lists `round{1,2,3,5}.playMode`: Unbound reloads scripts by restarting the
session (which emits `playMode:ExitingEditMode,playMode:EnteredPlayMode`), whereas the Unity
Editor reloads the domain in place inside Play mode. Every other value compares exact.
