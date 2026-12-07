# UnityEditor.SessionState persistence across domain reloads

Unity 6000.0.71f1, Play mode (`Assets/Editor/SessionStateReloadProbe.cs`). The canonical
`Reference/unity-6000.0.71f1/values.jsonl` was published from two byte-identical Unity 6000.0.71f1
Editor captures (`sr-r1`, `sr-r2`). Documented contract:
[SessionState](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SessionState.html)
("intended for storing and retrieving Editor session state that should survive assembly reloading";
cleared when Unity exits).

## Controls

* Initial state (`initial.*`): fresh Editor session starts with empty `SessionState` across all
  six value types (`Bool`, `Int`, `Float`, `String`, `Vector3`, `IntArray`).
* Round 1 (`EditorUtility.RequestScriptReload()`):
  - Reload-guard pattern (`probe.guard`) and values written inside
    `AssemblyReloadEvents.beforeAssemblyReload` (`probe.beforeReload`, `probe.beforeCount`) are
    already visible inside `[InitializeOnLoad]` immediately after reload (`round1.iol.*`).
  - All six value types persist with exact values: `Bool`, `Int` (including `MinValue`/`MaxValue`/0),
    `Float` (`-0.0f`, `NaN`, `±Infinity`, `float.Epsilon` bit patterns), `String` (empty, `null`
    coerced to `""`, quotes/newlines/tabs, Unicode), `Vector3` (normal and special floats), and
    `IntArray` (populated, empty, `null` coerced to `[]`, caller-mutation defensive copying).
  - Null keys alias `""` across reloads for every value type (`round1.nullkey.*`).
  - Cross-type independence (`Int`/`Float`/`String`/`Vector3`/`IntArray` on one key) and `Bool`/`Int`
    shared integer storage (`SetBool(true)` reads `1` via `GetInt`, `SetInt(42)` reads `true` via
    `GetBool`, `SetInt(0)` reads `false` via `GetBool(true)`, `EraseBool` erases the `Int` entry)
    both before (`before.boolint.*`) and after reload (`round1.boolint.*`).
  - Erased keys (`Erase*`) stay absent after reload.
* Round 2 (`CompilationPipeline.RequestScriptCompilation()`):
  - Overwrites, new keys, erasures, and untouched Round 1 entries all carry across a second
    consecutive reload (`round2.*` and `round2.iol.*`).

All values compare exact (`tolerance = 0`), with no residuals.
