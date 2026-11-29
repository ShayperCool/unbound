# Core utility APIs (`coreutils`)

Measures six core runtime/editor utility areas against the Unity 6000.0.71f1 Linux Editor
(`Reference/unity-6000.0.71f1/values.jsonl`, published from two agreeing GPU Editor captures):

- `UnityEngine.Snapping`: `Snap(float, float)`, `Snap(Vector2, Vector2)`, `Snap(Vector3, Vector3, SnapAxis)`,
  and internal `IsCardinalDirection(Vector3)` (zero, negative, midpoint rounding, NaN/Inf, axis masks, cardinal checks).
- `UnityEngine.NoAllocHelpers`: `SafeLength`, `ExtractArrayFromList`, `ExtractArrayFromListT`,
  `EnsureListElemCount`, `ResetListContents`, and `ResetListSize` (nulls, aliasing, clear-on-ensure,
  capacity growth, negative counts).
- `UnityEngine.TestTools.ExcludeFromCoverageAttribute`: `AttributeUsage` flags and construction.
- `UnityEngine.Analytics.IAnalytic.DataList<T>`: enumeration, `IData`, `JsonUtility` shape, empty/null/default behavior.
- `UnityEngine.Events.UnityEventBase`, `PersistentCall`, `PersistentCallGroup`, and `UnityEvent<T0..T3>`:
  `RegisterVoidPersistentListenerWithoutValidation`, typed `Add*`/`Register*` persistent listener helpers,
  `ValidateRegistration`, `FindMethod`, `FindMethod_Impl`, and protected `RegisterPersistentListener`.
- `UnityEngine.Networking.UnityWebRequest.suppressErrorsToConsole`: default value, pre-send toggling,
  post-send `InvalidOperationException`, and post-dispose `NullReferenceException`.

Run:
- `python3 tests/projects/coreutils/run.py gate`
- `python3 tests/projects/coreutils/run.py record --label r1` / `record --label r2` / `publish r1 r2`
