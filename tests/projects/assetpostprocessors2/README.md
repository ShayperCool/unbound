# `assetpostprocessors2` parity probe

Measures Unity 6000.0.71f1 `AssetPostprocessor` callbacks, callback ordering, camera/light descriptions, animated user properties, layered texture postprocessors, `OnPreprocessAsset` coverage across asset types, and `.meta` persistence of preprocessor edits.

## Unity 6000.0 documentation references

- [AssetPostprocessor](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.html)
- [AssetPostprocessor.OnPreprocessAnimation](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPreprocessAnimation.html)
- [AssetPostprocessor.OnPreprocessCameraDescription](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPreprocessCameraDescription.html)
- [AssetPostprocessor.OnPreprocessLightDescription](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPreprocessLightDescription.html)
- [AssetPostprocessor.OnPostprocessGameObjectWithAnimatedUserProperties](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPostprocessGameObjectWithAnimatedUserProperties.html)
- [AssetPostprocessor.OnPostprocessTexture2DArray](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPostprocessTexture2DArray.html)
- [AssetPostprocessor.OnPostprocessTexture3D](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPostprocessTexture3D.html)
- [AssetPostprocessor.OnPreprocessAsset](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AssetPostprocessor.OnPreprocessAsset.html)

## Assets and controls

1. **`Assets/Models/FullModel.fbx`**:
   - Contains a mesh (`ZMesh`), a physical perspective camera (`ACam`), an orthographic camera (`OrthoCam`), three lights (`BLight` spot, `DirLight` directional, `PointLight` point), and a node (`AnimProps`) with static, animated non-user (`A`), and animated user (`A+U`) properties (`animWeight`, `animRetarget`).
   - Verifies exact callback order: `OnPreprocessAsset` → `OnPreprocessModel` → per top-level node depth-first (`OnPreprocessMaterialDescription` / `OnAssignMaterialModel`, `OnPostprocessGameObjectWithUserProperties`, `OnPreprocessCameraDescription`, `OnPreprocessLightDescription`, `OnPostprocessMeshHierarchy`) → `OnPostprocessGameObjectWithAnimatedUserProperties` → `OnPreprocessAnimation` → `OnPostprocessAnimation` → `OnPostprocessModel`.
   - Verifies `CameraDescription` / `LightDescription` properties and initial `Camera` / `Light` component values, plus persistence of mutations (`camera.depth`, `light.bounceIntensity`).
   - Verifies `OnPostprocessGameObjectWithAnimatedUserProperties` receives `A+U` properties (not `A`-only properties) with `path = ""` and `type = typeof(Animator)`, and retargeting `bindings[i]` updates the final `AnimationClip` curve.
2. **`Assets/Models/NoCamLight.fbx`** (control):
   - Same FBX with `importCameras: 0`, `importLights: 0`, `importAnimation: 0`, `importAnimatedCustomProperties: 0`.
   - Verifies camera/light/animation/animated-user-property callbacks are skipped and no `Camera`, `Light`, or `AnimationClip` objects are imported.
3. **`Assets/Models/AnimPreprocessEdit.fbx`** (control):
   - `importAnimation: 1`, `importAnimatedCustomProperties: 0`, `extraUserProperties: [animWeight]`.
   - Verifies `OnPreprocessAnimation` edits (`clipAnimations` rename + `loopTime = true` and `userData`) take effect on `OnPostprocessAnimation`, the final clip asset, and the `.meta` on disk; also confirms `extraUserProperties` alone does not trigger `OnPostprocessGameObjectWithAnimatedUserProperties`.
4. **`Assets/Tex/ArrayTex.png`**, **`ArrayUnreadable.png`**, **`VolTex.png`**, **`VolUnreadable.png`**:
   - Flipbook `Texture2DArray` and `Texture3D` imports (`isReadable: 1` and `isReadable: 0` controls).
   - Verifies `OnPostprocessTexture2DArray` / `OnPostprocessTexture3D` receive readable `RGBA32` textures, keep pixel and sampler edits (`filterMode`, `wrapModeW`), and restore `isReadable` to `false` on non-readable imports.
5. **Non-model/non-texture assets**:
   - Folder (`Assets/Misc`), native-format assets (`Mat.mat`, `Data.asset`, `Probe.unity`), font (`Sample.ttf`), shaders (`Simple.shader`, `Simple.compute`, `Helper.cginc`), and an embedded package (`Packages/com.unbound.testpkg/package.json` with `PackageManifestImporter`, `Runtime/PkgNote.txt` with `TextScriptImporter`).
   - Verifies `OnPreprocessAsset` runs with the expected importer class and persists `userData` edits to `.meta`.
6. **`.meta` write controls**:
   - `Assets/Tex/MetaChanged.png` (mutated `userData` writes `.meta`), `Assets/Tex/MetaUnchanged.png` (no changes leaves `.meta` untouched), and `Assets/Tex/MetaFresh.png` (newly created asset sees `importSettingsMissing == true` on first import, writes settings to `.meta`, then sees `importSettingsMissing == false` and persisted settings on reimport).

## Running

```bash
python3 tests/projects/assetpostprocessors2/run.py gate
```

Canonical reference: `Reference/unity-6000.0.71f1/values.jsonl` (verified from two byte-identical Unity 6000.0.71f1 Linux Editor batch captures).
