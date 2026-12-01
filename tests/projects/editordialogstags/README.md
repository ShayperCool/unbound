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

## Usage

```bash
python3 tests/projects/editordialogstags/run.py record --profile edit --label edit-a
python3 tests/projects/editordialogstags/run.py record --profile edit --label edit-b
python3 tests/projects/editordialogstags/run.py publish --profile edit edit-a edit-b
python3 tests/projects/editordialogstags/run.py record --profile cycle --label cycle-a
python3 tests/projects/editordialogstags/run.py record --profile cycle --label cycle-b
python3 tests/projects/editordialogstags/run.py publish --profile cycle cycle-a cycle-b
python3 tests/projects/editordialogstags/run.py gate
```

## Reference

- `Reference/unity-6000.0.71f1/edit/values.jsonl`: two independent, byte-identical Linux batch
  captures. (`DisplayDialogComplex` logs `Assert:Cancelling DisplayDialog: ...` on macOS batch
  mode, whereas the Linux batch-mode Editor logs nothing — matching `tests/projects/editorui` —
  so Unbound follows the Linux reference per `AGENTS.md`.)
- `Reference/unity-6000.0.71f1/cycle/values.jsonl`: two independent, byte-identical macOS batch
  captures.

Values compare exactly (tolerance 0). Windowed interactive opt-out dialog clicks, non-6000.0
release families, `GameObject.CompareTag(TagHandle)` after `RemoveTag`, and re-adding a previously
removed tag to an already-tagged `GameObject` are not recorded.
