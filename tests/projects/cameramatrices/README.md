# cameramatrices

The exact bits of a camera's matrices and of its transform's matrices, in the Unity Editor and in
Unbound (built-in render pipeline, an empty scene; `Assets/Scripts/CameraMatricesProbe.cs` runs
after the scene loads and writes `values.jsonl` into `$CAMERA_MATRICES_OUT`). Each value is the
matrix's 16 elements in `Matrix4x4` index order (column-major), as hexadecimal float bits, so a
difference of one float step or of the sign of a zero shows.

- `projection/fov F`: `Camera.projectionMatrix` at fields of view 1 to 179 (aspect 16:9 set on
  the camera, clip planes 0.3 and 1000); `projection/aspect A`: aspects set on the camera;
  `projection/target WxH`: the aspect of a target texture (its value follows the matrix);
  `projection/clip N F`: other clip planes; `projection/orthographic ...`: orthographic sizes.
- `gpu projection/...`: `GL.GetGPUProjectionMatrix` of the 60-degree projection, into the screen
  and into a texture (OpenGL Core: as the device draws with it).
- `world to camera/R at P`, `camera to world/R at P`, `world to local/R at P`,
  `local to world/R at P`: `Camera.worldToCameraMatrix`, `Camera.cameraToWorldMatrix` and the
  transform's `worldToLocalMatrix` and `localToWorldMatrix` of a root camera at nine rotations
  (Euler angles, a raw quaternion, identity; `rotation/R` records the quaternion the transform
  holds) and four positions (0: (0, 1.5, -6), 1: (123.456, -7.89, 1000.5), 2: the origin,
  3: (-0.001, 200000, 3)); `culling/R`: `Camera.cullingMatrix` at position 0.
- `... child of scaled parent`, `... child of nonuniform parent`: the camera under a parent at
  (1, 2, 3), turned 30 degrees about y, scaled 2 (then (1, 3, 0.5)).

Measured in the Unity 6000.0.71f1 Editor (Linux, OpenGL Core; two identical batch captures).
Unbound matches all 198 rows. The rules: `projectionMatrix` is the single-precision
`Matrix4x4.Perspective`; the transform's `worldToLocalMatrix` builds each level from the inverse
rotation's matrix with its exact off-diagonal zeros positive, rows scaled by the reciprocal scale,
translated by the negated position (summed x + (y + z)); `worldToCameraMatrix` is
`Matrix4x4.Scale(1, 1, -1)` times that inverse of the world position and rotation without scale
(also under a scaled parent); `cameraToWorldMatrix` is the single-precision `Matrix4x4.inverse` of
`worldToCameraMatrix`; `cullingMatrix` is the product of projection and view. Physical-camera
projections and a camera to world matrix of a set `worldToCameraMatrix` are not measured.

```bash
python3 tests/projects/cameramatrices/run.py record --label a
python3 tests/projects/cameramatrices/run.py record --label b
python3 tests/projects/cameramatrices/run.py publish a b
python3 tests/projects/cameramatrices/run.py gate
```

## Current camera

The `setup-current` profile measures `Camera.SetupCurrent` on the Unity 6000.0.71f1 Linux
Editor with the built-in render pipeline. Selecting a camera sets `Camera.current`, binds its
render target and sets the viewport, GL view and projection. Clearing it unbinds the target and leaves
the GL matrices in place. The probe draws the same off-centre triangle with two orthographic
sizes and reads a pixel to distinguish the projections.

An explicit render restores the previous camera. Pre-cull code can select another camera.
A visibility callback sees the rendering camera and the GL view set before culling.
A selection during pre-render stays current through post-render. The probe also checks the
main-thread restriction and the null result when assigning a destroyed camera. Clearing a live
selection with null or a destroyed camera preserves the projection used by immediate drawing.

A culling-group callback can set a new current camera during culling. Unity keeps that choice
through the subsequent visibility callback. A camera set up with two color buffers clears
both. A separate depth attachment retains a nearer triangle even when the color texture's own
depth is empty. The control binds the opposite depth buffer before each selection. A half-width
viewport moves the triangle's written pixels. Selecting a camera after its target texture has
been destroyed binds the screen.

The windowed `setup-lifecycle` profile covers destroying a selected camera during offscreen
UI Toolkit repaint and taking a double-size screenshot at the end of a frame with a camera
selected manually. A standalone offscreen render restores the previously selected camera's view
and the caller's active target. Both ordinary and manually selected screen reads in Update record
the outside-drawing error. A supersized capture with a scriptable render pipeline restores the
selected camera after rendering an enabled screen camera.

```sh
python3 tests/projects/cameramatrices/camera_current.py record setup-a
python3 tests/projects/cameramatrices/camera_current.py record setup-b
python3 tests/projects/cameramatrices/camera_current.py publish setup-a setup-b
UNBOUND=/path/to/unbound python3 tests/projects/cameramatrices/camera_current.py gate setup-engine
```
