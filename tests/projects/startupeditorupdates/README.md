# Editor updates and static state from startup import

A fresh project imports `Assets/Startup.txt` before entering Play mode. Its
`OnPostprocessAllAssets` sets static flags (`s_StartupStatic`, `s_UpdateQueued`),
records a `SessionState` value, removes an update handler registered by an
`InitializeOnLoad` static constructor, and schedules another update handler that
waits for Play mode before deleting the imported asset and clearing
`s_UpdateQueued`. During Play mode, a later import of `Assets/Later.txt` is
guarded by `s_UpdateQueued` before scheduling its own deletion.

The Unity 6000.0.71f1 Editor runs the startup import under both settings. When
entering Play reloads the domain, the Play domain starts with fresh static
fields (`startup.static` false, `later.alreadyQueued` false) and fresh update
handlers (`startup.update` false, `existing.update` true), both startup files
survive, `SessionState` persists across the reload (`session.kept` true), and
the guarded later import deletes `Assets/Later.txt` and its metadata. With
domain reload disabled, static fields and update delegate changes carry into
Play (`startup.static` true, `startup.update` true, `existing.update` false,
startup files removed), `DeleteStartupInPlay` clears `s_UpdateQueued` before the
later import, and the later import also removes its files.

See the Unity 6000.0 documentation for [domain reload](https://docs.unity.com/en-us/engine/6000.0/manual/programming-environment/code-reload-serialization/code-reloading-editor/domain-reloading),
[InitializeOnLoad](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityeditor/initializeonloadattribute),
[SessionState](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityeditor/sessionstate),
and [OnPostprocessAllAssets](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityeditor/assetpostprocessor/onpostprocessallassets).

Record on the Linux GPU Editor and compare exact values:

    python3 tests/projects/startupeditorupdates/run.py record --label a
    python3 tests/projects/startupeditorupdates/run.py record --label b
    python3 tests/projects/startupeditorupdates/run.py publish a b
    python3 tests/projects/startupeditorupdates/run.py gate
