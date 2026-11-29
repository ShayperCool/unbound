# Editor Help, Unsupported, and AssetPreview APIs

Probes `UnityEditor.Help`, `UnityEditor.Unsupported` non-GUI utilities, and
`UnityEditor.AssetPreview.GetMiniTypeThumbnail` against the Unity 6000.0.71f1 Editor
(two agreeing macOS batch-mode Editor captures).

```sh
python3 tests/projects/editorhelpunsupported/run.py record --label run1
python3 tests/projects/editorhelpunsupported/run.py record --label run2
python3 tests/projects/editorhelpunsupported/run.py publish run1 run2
UNBOUND_CLI=<unbound> python3 tests/projects/editorhelpunsupported/run.py gate
```
