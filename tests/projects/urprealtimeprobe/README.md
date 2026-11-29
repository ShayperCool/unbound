# URP Realtime ReflectionProbe Probe

Measures realtime `ReflectionProbe` rendering and `Camera.RenderToCubemap` under URP 17
(Linear color space, Forward renderer, `QualitySettings.realtimeReflectionProbes = true`):

- **Scene `OnAwake` LDR probe (`scene_ldr.*`, `scene_ldr.png`)**: scene-serialized
  `ReflectionProbe` (`mode = Realtime`, `refreshMode = OnAwake`, `timeSlicingMode = AllFacesAtOnce`,
  `hdr = false`, `resolution = 32`) inside a 6-color room with a top-edge orientation stripe on
  `+Z`. Records texture format, `graphicsFormat`, `filterMode` (`Trilinear`), mip count, `sRGB`,
  `textureHDRDecodeValues`, mip 0 face centers, `+Z` top/bottom (Y-orientation & culling check),
  mip 3 glossy convolution, and a rendered frame of metallic spheres (`smoothness = 0.95` and `0.45`).
- **`ViaScripting` HDR probe (`hdr.*`, `hdr_spheres.png`)**: runtime-created HDR realtime probe
  (`hdr = true`, `resolution = 32`, `NoTimeSlicing`) with an emissive wall (`> 1.0` radiance).
  Checks `RenderProbe()`, `IsFinishedRendering`, `filterMode`, HDR radiance preservation, glossy
  mip 3, and metallic sphere rendering.
- **`EveryFrame` probe (`every_frame.*`, `every_frame_cull_first.*`, `every_frame_cull_second.*`)**:
  inspects `CullingResults.visibleReflectionProbes` and reflection camera state (`fieldOfView`,
  `orthographic`) inside `RenderPipelineManager.beginCameraRendering` during the probe's first
  capture (when `texture` is `null`) and second capture (when `texture` is the previous
  `realtimeTexture`), then changes wall color and verifies automatic update without self-sampling.
- **`QualitySettings.realtimeReflectionProbes = false` (`disabled.*`)**: verifies a realtime probe
  does not render when disabled.
- **`Camera.RenderToCubemap` (`render_to_cubemap.*`)**: renders 6 faces into an `ARGBHalf` cube
  `RenderTexture` under URP and checks face colors and top/bottom orientation.

Numeric values are compared with tolerance `0.02` (`run.py`); `scene_ldr.png` and
`hdr_spheres.png` are gated by `image_limits.json`.

## Usage

```bash
python3 tests/projects/urprealtimeprobe/run.py record --label run-a
python3 tests/projects/urprealtimeprobe/run.py record --label run-b
python3 tests/projects/urprealtimeprobe/run.py publish run-a run-b
python3 tests/projects/urprealtimeprobe/run.py gate
```
