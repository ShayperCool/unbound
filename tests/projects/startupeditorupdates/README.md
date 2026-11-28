# Editor updates scheduled by startup import

A fresh project imports `Assets/Startup.txt` before entering Play mode. Its
`OnPostprocessAllAssets` removes an update handler registered by an
`InitializeOnLoad` static constructor and schedules another. The new handler
waits for Play mode before deleting the imported asset.

The Unity 6000.0.71f1 Editor runs the startup import under both settings. When
entering Play reloads the domain, the startup update does not run and both
files survive. The new domain registers the initializer's update again. With
domain reload disabled, the change to the update delegate carries into Play
and the startup asset and its metadata are removed. An ordinary import during
Play schedules its own deletion in both profiles.

See the Unity 6000.0 documentation for [domain reload](https://docs.unity.com/en-us/engine/6000.0/manual/programming-environment/code-reload-serialization/code-reloading-editor/domain-reloading),
[InitializeOnLoad](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityeditor/initializeonloadattribute),
and [OnPostprocessAllAssets](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityeditor/assetpostprocessor/onpostprocessallassets).

Record on the Linux GPU Editor and compare exact values:

    python3 tests/projects/startupeditorupdates/run.py record --label a
    python3 tests/projects/startupeditorupdates/run.py record --label b
    python3 tests/projects/startupeditorupdates/run.py publish a b
    python3 tests/projects/startupeditorupdates/run.py gate
