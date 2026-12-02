# modelaudioimporters

Measures `UnityEditor.ModelImporter` settings, flag interactions, clamping, avatar source references, `ExtractTextures`, and `UnityEditor.AudioImporter` per-platform sample setting overrides plus exact `.meta` persistence on `SaveAndReimport()` against the Unity 6000.0.71f1 Editor.

## Commands

- Record two independent Unity Editor runs:
  `python3 tests/projects/modelaudioimporters/run.py record --label r1a`
  `python3 tests/projects/modelaudioimporters/run.py record --label r1b`
- Publish the canonical reference:
  `python3 tests/projects/modelaudioimporters/run.py publish r1a r1b`
- Verify Unbound against the reference:
  `python3 tests/projects/modelaudioimporters/run.py gate`
