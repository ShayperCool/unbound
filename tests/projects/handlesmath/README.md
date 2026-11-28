# Handles and HandleUtility without a scene view: math, projection, picking

The Unity 6000.0.71f1 Play mode capture (batch mode, two identical captures) measures, using
RenderTexture-backed perspective and orthographic cameras and an IMGUIContainer on a 320x180
RenderTexture panel:

- outside `OnGUI`: the 11 handle colours, `lineThickness`, `inverseMatrix` (default, TRS,
  `DrawingScope`, singular with and without translation, zero, non-affine/perspective,
  near-singular and tiny scales), `nearestControl`, `GetHandleSize` and `WorldToGUIPoint(WithDepth)`
  without a camera, through `Handles.matrix`, and with an explicit camera; 2D line math
  (`DistancePointToLine`, `DistancePointToLineSegment`), `EncodeSelectionId` / `DecodeSelectionId`,
  `Handles.MakeBezierPoints`, `HandleUtility.DistancePointBezier` (including short-curve segment
  thresholds), internal `Handles.SetDiscSectionPoints` (including `from` and `normal` threshold
  controls), `CalcLineTranslation`, `WorldPointToSizedRect` across all 9
  `TextAnchor` values, outside-GUI behaviour of `SetCamera` / `BeginGUI` / `EndGUI` / mouse-dependent
  members, and worker-thread checks on native bindings;
- inside an `IMGUIContainer` `Layout` pass: `EditorGUIUtility.pixelsPerPoint`, `GUIClip.visibleRect`,
  `Handles.SetCamera(Rect, Camera)` (with and without `targetTexture`, and inside `GUI.BeginGroup`),
  `Handles.BeginGUI(Rect)`, `Handles.SetCamera` on `Repaint` (camera vs `null`), `BeginGUI`/`EndGUI`
  with a camera and null event;
- scripted events (`Layout`, `MouseMove`, `MouseDown`, `MouseDrag` with modifiers): `GetHandleSize`,
  `WorldToGUIPoint(WithDepth)`, `GUIPointToScreenPixelCoordinate`, `GUIPointToWorldRay` (and its
  error log without a camera), the `DistanceTo*` and `ClosestPointTo*` members,
  `CalcLineTranslation` and `WorldPointToSizedRect` without a camera, through perspective and
  orthographic cameras, with `Handles.matrix`, and inside `GUI.BeginGroup`; `BeginHandles` /
  `EndHandles`, `AddControl`, `AddDefaultControl`, `nearestControl`, and all 8 cap functions'
  picking passes; `acceleration`, `niceMouseDelta` and `niceMouseDeltaZoom`.

Nothing in the probe draws handles: the caps' Repaint pass and drawing helpers are not measured.
Tolerance: `1e-4` (floating-point projection and trigonometry).

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/handlesmath/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/handlesmath/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/handlesmath/run.py publish native-a native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/handlesmath/run.py gate
```

The probe uses `tests/projects/uitkbindings` (`Assets/Scenes`, `Packages`, `ProjectSettings`) and
`tests/projects/imguiskin` (`Assets/Editor`).
