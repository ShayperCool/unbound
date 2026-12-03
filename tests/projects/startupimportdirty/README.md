# Startup import load-time dirtying, unsaved edits, and jobs across Play domain reload

Measures Unity 6000.0.71f1 behavior across Edit-mode startup import (`OnPostprocessAllAssets`
with `didDomainReload == true`) into Play mode (with domain reload enabled):

1. Loading a prefab containing `SpriteRenderer` and `ParticleSystemRenderer` (`Assets/Renderers.prefab`)
   leaves the prefab and its renderer components clean (`IsDirty == false`) in Edit and Play.
2. Importing a `ScriptedImporter` asset (`Assets/ImportedDirty.sdirty`) whose `OnImportAsset`
   creates a `ScriptableObject` whose `OnEnable` calls `EditorUtility.SetDirty(this)` and a
   `GameObject` with a `SpriteRenderer` marked dirty leaves every imported object clean after
   import and across Play domain reload.
3. Mutating and dirtying an unsaved YAML `ScriptableObject` (`Assets/StartupYaml.asset`) and an
   unsaved prefab (`Assets/EditBox.prefab`) during startup `OnPostprocessAllAssets` without
   calling `AssetDatabase.SaveAssets()`.
4. Scheduling `IJob` and `IJobParallelFor` during Edit-mode startup and scheduling the same job
   types again in Play mode after domain reload.

Record on the Linux GPU Editor and compare exact values:

    python3 tests/projects/startupimportdirty/run.py record --label a
    python3 tests/projects/startupimportdirty/run.py record --label b
    python3 tests/projects/startupimportdirty/run.py publish a b
    python3 tests/projects/startupimportdirty/run.py gate
