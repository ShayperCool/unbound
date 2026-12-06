# editordialogstags

Records Unity 6000.0.71f1 Editor behaviour (batch mode) for:

- `dialog.*`: `EditorUtility.GetDialogOptOutDecision`, `EditorUtility.SetDialogOptOutDecision`,
  both opt-out `EditorUtility.DisplayDialog` overloads (`ForThisMachine` backed by `EditorPrefs`,
  `ForThisSession` backed by `SessionState`, invalid `DialogOptOutDecisionType`, null/empty keys,
  opted-in vs opted-out calls, and empty button/text validation), and `EditorUtility.DisplayDialogComplex`
  batch-mode return, logging and validation.
- `mobile.*`: `InternalEditorUtility.IsMobilePlatform(BuildTarget)` across every `BuildTarget` enum
  value and out-of-range integers.
- `removetag.*` (`edit` and `cycle` profiles): `InternalEditorUtility.RemoveTag(string)` in Edit mode
  and across an Edit -> Play -> Edit cycle — worker-thread check, cold missing-tag removal, removing a
  middle tag assigned to a `GameObject`, live `InternalEditorUtility.tags` / `SerializedObject` /
  `GameObject.tag` / `CompareTag` / `FindWithTag` / dirty count / on-disk `TagManager.asset` bytes,
  built-in/missing/null/empty/case-mismatch calls, special-character tags, removing all custom tags
  until empty and re-adding, and Play-mode revert on leaving Play mode while preserving pending Edit-mode
  removals.
- `taghandle.*`, `readd.*`, `editorprefs.*`, `sessionstate.*` (`rest` profile): `TagHandle`
  (`default(TagHandle)`, `GetExistingTag`, `ToString`, worker-thread checks, destroyed `GameObject`),
  `GameObject.CompareTag(TagHandle)` / `Component.CompareTag(TagHandle)` before and after `RemoveTag`,
  re-adding a removed tag or adding a different tag to existing `GameObject`s (before and after
  `AssetDatabase.SaveAssets()` compaction and built-in tag restoration), and direct `EditorPrefs` /
  `SessionState` null keys (all getters, setters, erasers, `EditorPrefs.onValueWasUpdated`, null
  string/array values, and cross-type `SessionState` independence).

## Usage

```bash
python3 tests/projects/editordialogstags/run.py record --profile edit --label edit-a
python3 tests/projects/editordialogstags/run.py record --profile edit --label edit-b
python3 tests/projects/editordialogstags/run.py publish --profile edit edit-a edit-b
python3 tests/projects/editordialogstags/run.py record --profile cycle --label cycle-a
python3 tests/projects/editordialogstags/run.py record --profile cycle --label cycle-b
python3 tests/projects/editordialogstags/run.py publish --profile cycle cycle-a cycle-b
python3 tests/projects/editordialogstags/run.py record --profile rest --label rest-a
python3 tests/projects/editordialogstags/run.py record --profile rest --label rest-b
python3 tests/projects/editordialogstags/run.py publish --profile rest rest-a rest-b
python3 tests/projects/editordialogstags/run.py gate
```

## Reference

- `Reference/unity-6000.0.71f1/edit/values.jsonl`: two independent, byte-identical Linux batch
  captures (no log on `DisplayDialogComplex`).
- `Reference/unity-6000.0.71f1/edit-macos/values.jsonl`: two independent, byte-identical macOS batch
  captures (`DisplayDialogComplex` and opted-in `DisplayDialog` log
  `Assert:Cancelling DisplayDialog: <title> <message>\nThis should not be called in batch mode.`).
  `run.py` compares against `edit-macos` on macOS and `edit` on Linux.
- `Reference/unity-6000.0.71f1/cycle/values.jsonl`: two independent, byte-identical macOS batch
  captures.
- `Reference/unity-6000.0.71f1/rest/values.jsonl`: two independent, byte-identical macOS batch
  captures (platform-independent `TagHandle`, tag re-add/compaction, `EditorPrefs`, and
  `SessionState` behaviour).

Values compare exactly (tolerance 0). Windowed interactive opt-out dialog clicks and non-6000.0
release families are not recorded.
