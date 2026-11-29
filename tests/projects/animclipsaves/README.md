# animclipsaves

Measures Unity 6000.0.71f1 `AnimationClip` dirtying, range updates, `hasGenericRootTransform` vs
serialized `m_HasGenericRootTransform`, `SetCurve` float-curve overwrite order, partial Transform
`m_EditorCurves` edits via `AnimationUtility.SetEditorCurve`, and `MonoBehaviour.m_Enabled`
binding `customType` (`24`).

- Reference: two independent agreeing Linux batch-mode Unity 6000.0.71f1 Editor captures
  published to `Reference/unity-6000.0.71f1/values.jsonl`.
- Tolerance: `0` (exact match).
- Residuals (`residuals.json`): 2 pre-existing `AnimationClip.length` rows (`range.addStart.loaded`,
  `range.ranged.beforeSetCurve`) where Unbound's `length` returns `m_StopTime - m_StartTime`
  when `m_HasRange` is set while Unity returns the curve duration (`1`).

```sh
python3 tests/projects/animclipsaves/run.py record --label r1
python3 tests/projects/animclipsaves/run.py record --label r2
python3 tests/projects/animclipsaves/run.py publish r1 r2
python3 tests/projects/animclipsaves/run.py gate
```
