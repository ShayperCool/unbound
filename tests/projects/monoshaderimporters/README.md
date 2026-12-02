# monoshaderimporters

Records Unity 6000.0.71f1 Editor behaviour (batch mode) for `MonoImporter` and `ShaderImporter`:

- `mono.preset.*`, `mono.refsInternal.*`: reading pre-populated `executionOrder`, `icon`,
  `defaultReferences` via `GetExecutionOrder`, `GetIcon`, `GetDefaultReference(string)`,
  `GetDefaultReference(string, out int)`, `GetDefaultReferencesInternal`
- `mono.order.*`: `MonoImporter.SetExecutionOrder` (null script, normal/negative/boundary/out-of-range
  values, zero reset, non-`MonoBehaviour` script, immediate `.meta` persistence, staged edits flush
  and `OnPostprocessAllAssets` reimport)
- `mono.icon.*`: `MonoImporter.SetIcon` / `GetIcon` (persistent texture, runtime texture, clearing to
  `null`, before & after `SaveAndReimport`, `.meta` `icon:` YAML)
- `mono.refs.*`: `MonoImporter.SetDefaultReferences` / `GetDefaultReference` (basic set, built-in
  `type: 0` resource reference, null/runtime targets, duplicate names, null arrays, clearing with
  empty arrays, `.meta` `defaultReferences:` YAML)
- `shader.custom.*`, `shader.blank.*`: `ShaderImporter.GetShader`, `SetDefaultTextures` /
  `GetDefaultTexture`, `SetNonModifiableTextures` / `GetNonModifiableTexture` (preset reads, basic set
  + effect on `new Material(shader)`, null/runtime textures, duplicates, null arrays,
  clearing, `.meta` `defaultTextures:` & `nonModifiableTextures:` YAML)

## Usage

```bash
python3 tests/projects/monoshaderimporters/run.py record --label a
python3 tests/projects/monoshaderimporters/run.py record --label b
python3 tests/projects/monoshaderimporters/run.py publish a b
python3 tests/projects/monoshaderimporters/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical macOS batch captures.
Values compare exactly (tolerance 0).
