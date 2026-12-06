# Resources.UnloadAsset and UnloadUnusedAssets across asset kinds

`Assets/Scripts/UnloadAssetKindsProbe.cs` records Unity 6000.0.71f1 Editor behavior for
`Resources.UnloadAsset` and `Resources.UnloadUnusedAssets` across asset kinds that were previously
unmeasured:

- Serialized `Texture2D`, `Cubemap`, `Texture2DArray`, and `Texture3D` (`.asset`)
- Imported `Sprite` + `Texture2D` pair (`SpriteTex.png`), unloading each independently while verifying
  the sibling stays loaded and retains its runtime edits
- Imported `Font` (`TestFont.ttf`), `Shader` (`TestShader.shader`), `ComputeShader`
  (`TestCompute.compute`), and `AudioClip` (`TestAudio.wav`)
- Serialized `AnimationClip` (`TestClip.anim`)
- `MonoScript` (refused with Unity's individual-asset error and kept loaded)
- Shared-file multi-object asset (`SharedBundle.asset`: main `ScriptableObject`, sub
  `ScriptableObject`, and sub `Material`), unloading each object individually without disturbing its
  siblings
- `Resources.UnloadUnusedAssets` across clean and dirty `Material`, `ScriptableObject`, serialized
  textures, `Sprite`, `Font`, `Shader`, `ComputeShader`, `AnimationClip`, and `AudioClip`

Unity 6000.0 Scripting API references:
- https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Resources.UnloadAsset.html
- https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Resources.UnloadUnusedAssets.html

Measured in the Unity 6000.0.71f1 Editor (two byte-identical captures published to
`Reference/unity-6000.0.71f1/values.jsonl`, 206 keyed observations + `complete`):
- All 192 `Resources.UnloadAsset` observations plus the 3 matching `UnloadUnusedAssets` observations
  (`unused.after.dirtyMat`, `unused.after.shader`, `unused.dirtyMatColor`) match exact (195/206).
- The remaining 11 `unused.after.*` keys are recorded in `residuals.json`: Unbound intentionally keeps
  non-`TextAsset` assets loaded during `Resources.UnloadUnusedAssets` because its reachability walk
  does not inspect stack frames or statics of classes with class initialization.

Commands:

    python3 tests/projects/unloadassetkinds/run.py create               # author canonical fixtures via Editor
    python3 tests/projects/unloadassetkinds/run.py record --label A     # Editor capture (GPU)
    python3 tests/projects/unloadassetkinds/run.py publish A B          # require two identical captures
    python3 tests/projects/unloadassetkinds/run.py gate                 # compare Unbound vs Reference/
