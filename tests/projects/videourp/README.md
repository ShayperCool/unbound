# VideoPlayer URP camera planes probe

Measures `VideoPlayer` `CameraFarPlane` and `CameraNearPlane` rendering under the
Universal Render Pipeline (URP) against Unity 6000.0.71f1:

- `cam_far_opaque`, `cam_far_half`, `cam_far_sky`, `cam_far_inside`
- `cam_near_half`, `cam_near_inside`, `cam_near_stretch`, `cam_near_noscaling`
- `cam_far_ortho` (orthographic camera)
- `cam_layer_culled` (`camera.cullingMask` excludes the `VideoPlayer` GameObject's layer)
- `cam_both_planes` (simultaneous far and near plane players on one camera)
- `cam_trans_far`, `cam_trans_near` (transparent sorting order relative to a translucent URP quad)
- `modeSwitch.*` (control measuring state and deferred re-attachment when `renderMode` switches on a paused prepared player)
- `image_limits.json` gates all 13 PNG renders at pixel-exact parity (`mean: 0.0`, `worst: 0`, `over8: 0`).

Usage:

    python3 tests/projects/videourp/run.py record --label run-a
    python3 tests/projects/videourp/run.py record --label run-b
    python3 tests/projects/videourp/run.py publish run-a run-b
    python3 tests/projects/videourp/run.py gate
