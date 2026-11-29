# Editor Tools, GUID, FileUtil, and CompilationPipeline Reference APIs

Probes `UnityEditor.GUID`, `UnityEditor.FileUtil` internal read-only/write helpers,
`UnityEditor.Compilation.CompilationPipeline` assembly definition reference helpers, and
`UnityEditor.Tools` non-visual state against the Unity 6000.0.71f1 Editor (two agreeing macOS
batch-mode Editor captures).

```sh
python3 tests/projects/editortoolsapi/run.py record --label run1
python3 tests/projects/editortoolsapi/run.py record --label run2
python3 tests/projects/editortoolsapi/run.py publish run1 run2
UNBOUND_CLI=<unbound> python3 tests/projects/editortoolsapi/run.py gate
```
