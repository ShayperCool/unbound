# handlesmanipulators

Measures Unity 6000.0.71f1 `Handles` 3D manipulator controls and `HandleUtility` constraint helpers
in Editor Play mode (`-batchmode` with a `RenderTexture`-backed `UIDocument` + `IMGUIContainer`
and RenderTexture `Camera`s):

- `Handles` helpers: `GetColorByAxis`, `ToActiveColorSpace`, `IsHovering`, `SetupHandleColor`,
  `GetFadedAxisColor`, `GetCameraViewLerpForWorldAxis`, `GetCameraViewFrom`, `realHandleColor`,
  `handleLength`, `proportionalScale`, `cubeMesh`, `coneMesh`, `cylinderMesh`, `sphereMesh`,
  `quadMesh`, `staticColor`, `staticBlend`, `backfaceAlphaMultiplier`, `s_ColliderHandleColor`,
  `s_ColliderHandleColorDisabled`, `s_BoundingBoxHandleColor`, `s_HoverIntensity`,
  `s_HoverExtraThickness`, `s_HoverExtraScale`, `s_DisabledHandleColor`, `constrainProportionsScaleHandleColor`.
- `HandleUtility.CalcParamOnConstraint`, `HandleUtility.CalcPositionOnConstraint`,
  `HandleUtility.DistanceToRectangleInternalWorldSpace`.
- Scripted `Layout -> MouseDown -> MouseDrag -> MouseUp` and `Repaint` event sequences for:
  - `Handles.Button` (public + internal overloads, `UnityEditorInternal.Button.Do`)
  - `Handles.Slider` (all 4 public overloads, `UnityEditorInternal.Slider1D.Do`)
  - `Handles.Slider2D` (all 8 public overloads, `UnityEditorInternal.Slider2D.Do`)
  - `Handles.FreeMoveHandle` (all 4 public overloads, `UnityEditorInternal.FreeMove.Do`)
  - `Handles.Disc` (both public overloads, `UnityEditorInternal.Disc.Do`)
  - `Handles.FreeRotateHandle` (both public overloads, `UnityEditorInternal.FreeRotate.Do`)
  - `Handles.ScaleSlider` (both public overloads, `UnityEditorInternal.SliderScale.DoAxis`)
  - `Handles.ScaleValueHandle` (both public overloads, `UnityEditorInternal.SliderScale.DoCenter`)
  - `Handles.RadiusHandle` (both public overloads + `DoRadiusHandle`)
  - `Handles.PositionHandle` / `Handles.DoPositionHandle`
  - `Handles.RotationHandle` / `Handles.DoRotationHandle`
  - `Handles.ScaleHandle` / `Handles.DoScaleHandle`
  - `Handles.TransformHandle` (all 7 public overloads)
  - Outside-OnGUI exception and control-ID consumption checks.

## Commands

```sh
python3 tests/projects/handlesmanipulators/run.py record /tmp/hm-a
python3 tests/projects/handlesmanipulators/run.py record /tmp/hm-b
python3 tests/projects/handlesmanipulators/run.py publish /tmp/hm-a /tmp/hm-b
python3 tests/projects/handlesmanipulators/run.py check
```
