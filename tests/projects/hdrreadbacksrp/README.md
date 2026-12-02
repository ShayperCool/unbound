# hdrreadbacksrp

Measures Unity 6000.0.71f1 Editor behaviour for:
- `UnityEditor.ColorPickerHDRConfig` constructor and public fields.
- Obsolete `ColorPickerHDRConfig` overloads of `EditorGUI.ColorField`, `EditorGUILayout.ColorField` (including verifying whether `GUILayoutOption[]` affects layout), and `MaterialEditor.TexturePropertyWithHDRColor` (valid color property and non-color property error log).
- `UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync` and `RequestIntoNativeSliceAsync` across `ComputeBuffer`, `GraphicsBuffer`, and `Texture2D` (full, range, mip, `TextureFormat`, `GraphicsFormat`, sub-region, cancel-before-completion, and error controls: null buffer, out-of-bounds range, destination too small).
- `UnityEditor.Rendering.ShaderSnippetData`, `UnityEditor.Rendering.ShaderCompilerData`, and `UnityEngine.Rendering.PlatformKeywordSet` default values and keyword bitmask operations (including high defines 31 and 32).
- `UnityEditor.Rendering.Analytics.GraphicsToolLifetimeAnalytic` (`WindowOpened<T>`, `WindowClosed<T>`, nested `Analytic.TryGatherData` JSON payload and null-metadata control) and `UnityEditor.Rendering.Analytics.GraphicsToolUsageAnalytic` (`ActionPerformed<T>`, nested `Analytic<T>.TryGatherData` JSON payload).

## Reference

`Reference/unity-6000.0.71f1/values.jsonl` was published from two independent agreeing Unity 6000.0.71f1 Linux GPU Editor captures.

## Running

```bash
python3 tests/projects/hdrreadbacksrp/run.py gate
```
