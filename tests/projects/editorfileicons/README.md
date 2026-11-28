# Editor file icons

Unity 6000.0.71f1 selects the generic icon from a filename suffix. The probe reads icon texture names and dimensions in batch mode under the dark and light skins. It checks explicit names, type icons, alternate suffixes, an unknown suffix, the difference between Find and Get, and casing that depends on the current culture. It uses existing Editor resources and records no pixels. Native repeats must agree before publishing the exact value reference for each skin.

The probe also calls both APIs from a worker thread. Recognized paths and the default icon lookup report the main-thread restriction of the lookup they use. The unknown Find path and the null input resolve before any resource lookup.

The generic .asset and video icons apply to paths with no indexed asset. Indexed .asset and video paths can use their own cached icons. Unbound returns a diagnostic for that case while those cache lookups are unsupported. The managed policy tests exercise this guard. Releases outside the measured family retain the unsupported diagnostic.

The Unity C# reference describes the suffix rules in [InternalEditorUtility](https://github.com/Unity-Technologies/UnityCsReference/blob/6000.0.71f1/Editor/Mono/InternalEditorUtility.cs). Unity's [FindTexture API](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/EditorGUIUtility.FindTexture.html) describes Editor icon resources, and [GetCachedIcon](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetDatabase.GetCachedIcon.html) describes per-asset results without loading the asset.
