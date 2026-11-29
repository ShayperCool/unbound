# editorjsonbuild

Measures `UnityEditor.Json`, `UnityEditor.BuildTargetConverter`,
`UnityEditor.PostprocessBuildPlayer` (boot config and streaming assets manifest path),
`UnityEditor.EditorBuildSettings` internal scene-list helpers, and
`UnityEditor.EditorUtility` path/state helpers against the Unity 6000.0.71f1 Editor.

```sh
python3 tests/projects/editorjsonbuild/run.py record --label r1
python3 tests/projects/editorjsonbuild/run.py record --label r2
python3 tests/projects/editorjsonbuild/run.py publish r1 r2
python3 tests/projects/editorjsonbuild/run.py gate
```
