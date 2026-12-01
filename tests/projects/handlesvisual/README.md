# handlesvisual

Measures visual `Handles` drawing, `*HandleCap` Repaint rendering, `Handles.zTest` depth testing,
`Handles.lighting` shading, `HandleUtility` built-in materials, GPU picking (`PickGameObject`,
`PickRectObjects`), and vertex snapping (`FindNearestVertex`) against the Unity 6000.0.71f1 Editor
on OpenGL Core and Vulkan.

## Contracts and controls

- Unity 6000.0 Scripting API: `Handles` (`DrawLine`, `DrawLines`, `DrawPolyLine`, `DrawDottedLine`,
  `DrawDottedLines`, `DrawAAPolyLine`, `DrawAAConvexPolygon`, `DrawBezier`, `DrawWireCube`,
  `DrawWireDisc`, `DrawWireArc`, `DrawSolidDisc`, `DrawSolidArc`, `DrawSolidRectangleWithOutline`,
  `CubeHandleCap`, `SphereHandleCap`, `ConeHandleCap`, `CylinderHandleCap`, `RectangleHandleCap`,
  `DotHandleCap`, `CircleHandleCap`, `ArrowHandleCap`, `zTest`, `lighting`) and `HandleUtility`
  (`handleMaterial`, `PickGameObject`, `PickRectObjects`, `FindNearestVertex`).
- Depth-test control (`ztest_depth.png`, `ztest.lessEqualOccluded`, `ztest.alwaysOnTop`): renders
  `FrontCube` into a non-HDR, non-MSAA `ARGB32` RenderTexture with `Hidden/Internal-Colored`
  (`_ZWrite = 1`, `ShaderUtil.allowAsyncCompilation = false` around `Camera.Render()`), then draws
  a red line and cube cap behind it with `Handles.zTest = LessEqual` (occluded) and a green line
  and cube cap behind it with `Handles.zTest = Always` (drawn on top).
- Picking and camera controls: front hit, miss (`pick.miss` and `pick.missMat == 0`), `ignore`,
  `filter` (including `Array.Empty<GameObject>()` and `new GameObject[] { null }`),
  `SceneVisibilityManager.DisablePicking`, `[SelectionBase]` first click (`pick.sideSelectBase`),
  picking-disabled `[SelectionBase]` parent (`pick.sideBaseDisabled`), second click when the
  selection base is already active (`pick.sideSecondClick`), 2-submesh `materialIndex` (`0` and `1`,
  plus `selectPrefabRoot: true` resetting `materialIndex` to `0` on an unselected plain object),
  `PickRectObjects` (unoccluded renderers + camera gizmo, far-clipped cube `pick.rectFarClipped`,
  diagonal corner miss `pick.rectDiagonalMiss`, partial-overlap `pick.rectHalfFront`, and spanning
  quad `pick.rectSpanningQuad`), `FindNearestVertex` (scene-wide, ignore list, explicit search
  list, empty list, and far-distance `vertex.farMiss`/`vertex.farMissGo`), null `Camera.current`
  `NullReferenceException` controls (`pick.nullCam`, `pick.rectNullCam`, `vertex.nullCam`),
  `Handles.SetCamera` effect on `RenderTexture.active`, `Handles.DrawAAPolyLine` short `colors`
  array diagnostic under `Repaint`, and non-white `Handles.color` with per-vertex `colors`
  (`aa.tintedMultiColorHasGreen`, `aa.tintedMultiColorHasRed`).
- Image limits (`image_limits.json`): `caps_lit_unlit.png`, `discs_and_arcs.png`, `lines_basic.png`,
  and `ztest_depth.png` match within `0.1` mean / `2` worst / `0` pixels over 8 (observed `0.00`
  mean and `0..1` worst on both OpenGL Core and Vulkan). `aa_and_polys.png` matches pixel-for-pixel
  on the uniform `DrawAAPolyLine`, `DrawAAConvexPolygon`, and `DrawSolidRectangleWithOutline`
  regions, with a recorded residual on the multi-color `DrawAAPolyLine(width, colors, points)` band
  where Unity 6000.0.71f1 shifts per-vertex colors diagonally across the strip while Unbound
  assigns `colors[i]` to both strip vertices of point `i`.

## Usage

```bash
python3 tests/projects/handlesvisual/run.py gate
```

Authoring and publishing a new canonical reference (two agreeing Linux GPU Editor captures per
graphics device):

```bash
python3 tests/projects/handlesvisual/run.py record --label gl1 --device opengl
python3 tests/projects/handlesvisual/run.py record --label gl2 --device opengl
python3 tests/projects/handlesvisual/run.py publish gl1 gl2 --device opengl
python3 tests/projects/handlesvisual/run.py record --label vk1 --device vulkan
python3 tests/projects/handlesvisual/run.py record --label vk2 --device vulkan
python3 tests/projects/handlesvisual/run.py publish vk1 vk2 --device vulkan
```
