# editoruserbuildsettings

Measures `UnityEditor.EditorUserBuildSettings`, `UnityEditor.EditorUserSettings`, and
`UnityEditor.BuildPipeline` target/group mapping helpers against the Unity 6000.0.71f1 Editor.

```sh
python3 tests/projects/editoruserbuildsettings/run.py record --label r1
python3 tests/projects/editoruserbuildsettings/run.py record --label r2
python3 tests/projects/editoruserbuildsettings/run.py publish r1 r2
python3 tests/projects/editoruserbuildsettings/run.py gate
```
