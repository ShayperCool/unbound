# UnityEngine.Object and ScriptableObject subclasses constructed with `new`

Unity 6000.0.71f1, Play mode (`Assets/Scripts/ObjectNewProbe.cs`). The canonical
`Reference/unity-6000.0.71f1/values.jsonl` was published from two byte-identical Unity 6000.0.71f1
Editor captures (`on-r5`, `on-r6`).

## Controls

* Direct `new` on `UnityEngine.Object` and non-engine subclasses deriving directly from it
  (`UserDirectObject`, `UserDerivedFromUserObject`, `ProbeNs.UserNamespacedObject`,
  `ProbeNs.OuterHolder.NestedObject`), plus `UserComponent`, `UserBehaviour`, `UserMonoBehaviour`:
  all produce uncreated wrappers (`GetInstanceID() == 0`, `(bool)o == false`, `o == null`,
  `o.name` and `o.hideFlags` throw `NullReferenceException`, `o.ToString() == "null"`,
  `Object.Instantiate(o)` throws `ArgumentNullException`, `Object.DestroyImmediate(o)` is a no-op,
  and all distinct uncreated wrappers compare equal to each other).
* Direct `new` on `ScriptableObject`, `GUISkin`, `StyleSheet`, `UserScriptableObject`,
  `ProbeNs.UserNamespacedSO`, and `ProbeNs.OuterHolder.NestedSO`: logs Unity's warning
  (`<UnityTypeName> must be instantiated using the ScriptableObject.CreateInstance method instead of new <Name>.`,
  where nested types use bare `<Name>` in both the warning and `Object.ToString()`), creates a live
  instance, and runs `Awake()`/`OnEnable()` inside the base `ScriptableObject()` constructor
  (seeing field initializers but not the derived constructor body).
* Control: `ScriptableObject.CreateInstance<UserScriptableObject>()` emits no warning and runs
  `Awake()`/`OnEnable()` after the derived constructor body finishes; `ScriptableObject.CreateInstance<GUISkin>()`
  emits zero logs, while setting `GUISkin.customStyles = null` logs `"custom styles is null"`.
* `UnityEditor.ObjectFactory.CreateInstance(typeof(Object))` and
  `ObjectFactory.CreateInstance(typeof(UserDirectObject))` throw `ArgumentException`.
* Worker-thread controls: `new Object()`, `new UserDirectObject()`, and `new UserMonoBehaviour()`
  succeed off the main thread; `new UserScriptableObject()` throws `UnityException`
  (`ScriptableObject.ctor can only be called from the main thread.`).
