# apvmodes

Adaptive Probe Volume modes beyond `apvlighting`'s L1 per-pixel baseline, drawn by the Unity
6000.0.71f1 Editor (URP 17) and by Unbound from the same bake:

- **SH bands L1 vs L2** (`ProbeVolumeSHBands.SphericalHarmonicsL1` / `SphericalHarmonicsL2`,
  `PROBE_VOLUMES_L1` / `PROBE_VOLUMES_L2`)
- **SH evaluation modes** (`ShEvalMode.PerPixel`, `ShEvalMode.PerVertex` / `EVALUATE_SH_VERTEX`,
  `ShEvalMode.Mixed` / `EVALUATE_SH_MIXED`)
- **Sky occlusion and sky shading direction** (`skyOcclusion`, `skyOcclusionShadingDirection`,
  `ProbeVolumesOptions.skyOcclusionIntensityMultiplier`, runtime `RenderSettings.ambientProbe`
  modulation)
- **Rendering layers** (`useRenderingLayers`, `renderingLayerMasks`, `bakedMaskCount = 4`,
  32-bit `R32_SFloat` validity masks, matched vs swapped vs unmapped rendering layer fallback)
- **Lighting scenarios and scenario blending** (`ProbeReferenceVolume.instance.lightingScenario`,
  `BlendLightingScenario`, `scenarioBlendingFactor`, `ProbeVolumeBlendStates.compute`)
- **GPU and disk streaming** (`supportProbeVolumeGPUStreaming`, `supportProbeVolumeDiskStreaming`,
  `AsyncReadManager`, `ProbeVolumeUploadData.compute`, `ProbeVolumeUploadDataL2.compute`)

## Scene and bake

`Assets/Scenes/Modes.unity` (made by `bake.py create`, `Assets/Editor/ApvModesSetup.cs`):
two adjacent chambers of static boxes (`ReceiveGI.LightProbes`, no lightmaps) separated by a
double-sided thin divider at `x = 0`:

- **Left chamber (`RoomA`, rendering layer bit 0)**: roofed (low sky visibility), red outer wall,
  warm red baked point light (`Default`) / cyan baked point light (`Cool`).
- **Right chamber (`RoomB`, rendering layer bit 1)**: open to the sky (high sky visibility), green
  outer wall, blue baked point light (`Default`) / magenta baked point light (`Cool`).
- A baked directional `Sun` rotates and changes color between the `Default` and `Cool` scenarios.
- `Modes Baking Set.asset` enables `skyOcclusion`, `skyOcclusionShadingDirection`,
  `useRenderingLayers` (`RoomA` = bit 0, `RoomB` = bit 1), and two scenarios (`Default`, `Cool`).

`bake.py bake` bakes both scenarios with `LightingSettings.Lightmapper.ProgressiveGPU` in the
Vulkan Editor (batch mode) and commits the resulting 24 authored files as
`Authored/unity-<release>/baked` (`tests/authored_project.py`): 7 cell `.bytes` files (shared,
bricks, support, `Default` L1/L2, `Cool` L1/L2), baking set, scene, and lighting data.

## Profiles and capture

`run.py` copies `Capture/` (`ApvModesRunner.cs`, `ApvModesProbe.cs`) into the assembled private
copy at `Assets/ApvModesCapture/` and patches `Assets/Settings/ProbeURP.asset` per profile:

| Profile | SH bands | SH eval mode | Scenarios | Blending | GPU + disk streaming |
|---|---|---|---|---|---|
| `l1-pixel` | L1 | PerPixel | on | on | off |
| `l2-pixel` | L2 | PerPixel | on | on | off |
| `l2-vertex` | L2 | PerVertex | off | off | off |
| `l1-mixed` | L1 | Mixed | off | off | off |
| `l2-streaming` | L2 | PerPixel | on | off | on |

In Play mode `ApvModesProbe` spawns matte spheres, normal-mapped spheres, a coarse 2-triangle quad,
a `LightProbeUsage.Off` sphere, and three spheres inside the mixed-layer probe cell
`x in [-1, 0], y in [1, 2], z in [0, 1]` (whose `-x` corners carry `RoomA` and `+x` corners carry
`RoomB`), and captures 96x96 textures:

- `grid-sky-on`, `grid-sky-off`, `grid-sky-dynamic`: 12 matte spheres across both chambers with
  `skyOcclusionIntensityMultiplier` 1 vs 0 and after changing `RenderSettings.ambientProbe` at
  runtime.
- `forward-plus`: same grid through the Forward+ renderer.
- `sh-eval`: normal-mapped spheres, coarse quad, and `LightProbeUsage.Off` sphere for PerPixel vs
  PerVertex vs Mixed SH evaluation.
- `layers-match`, `layers-swapped`, `layers-unmapped`: camera inside `RoomA` viewing the three
  spheres in the mixed-layer cell on `RoomA` (bit 0), `RoomB` (bit 1), and unmapped bit 2 (fallback
  to all layers).
- `scenario-cool`, `scenario-cool-fp`: after switching `lightingScenario = "Cool"` (Forward and
  Forward+; on `l2-streaming`, triggers a full unload and fresh GPU/disk stream of `Cool`).
- `scenario-blend-05`, `scenario-blend-08`: after `BlendLightingScenario("Default", 0.5f)` and
  `scenarioBlendingFactor = 0.8f` (profiles with blending enabled).

Rows (`values.jsonl`): initialized state, loaded state, SH bands, sky occlusion and shading
direction flags, video memory cost, active/other scenario, blending factor, SH eval mode, streaming
flags, and global shader keywords (`PROBE_VOLUMES_L1`, `PROBE_VOLUMES_L2`, `EVALUATE_SH_VERTEX`,
`EVALUATE_SH_MIXED`, `_LIGHT_LAYERS`).

### Controls (measured in the Unity 6000.0.71f1 Editor)

- **L1 vs L2**: `l1-pixel` vs `l2-pixel` differs on `grid-sky-off.png` (mean 1.56, worst 21, 38
  pixels > 8) and `grid-sky-on.png` (mean 0.95, worst 11).
- **PerPixel vs PerVertex**: `l2-pixel` vs `l2-vertex` differs across every stage (`sh-eval.png`:
  mean 41.21, worst 145; `grid-sky-on.png`: mean 37.37, worst 125).
- **PerPixel vs Mixed**: `l1-pixel` vs `l1-mixed` differs across every stage (`sh-eval.png`: mean
  39.05, worst 145; `grid-sky-on.png`: mean 34.26, worst 123); `l2-vertex` vs `l1-mixed` also
  differs (`grid-sky-off.png`: mean 5.75, worst 101; `sh-eval.png`: mean 2.73, worst 55).
- **Sky occlusion**: `grid-sky-on` vs `grid-sky-off` differs by mean 54.25 (worst 173, 7468
  pixels > 8); runtime `RenderSettings.ambientProbe` modulation (`grid-sky-on` vs
  `grid-sky-dynamic`) differs by mean 30.15 (worst 90, 6736 pixels > 8).
- **Rendering layers**: `layers-match` vs `layers-swapped` differs by mean 30.49 (worst 206, 1755
  pixels > 8); `layers-match` vs `layers-unmapped` differs by mean 2.06 (worst 45, 887 pixels > 8);
  `layers-swapped` vs `layers-unmapped` differs by mean 29.06 (worst 205, 1755 pixels > 8).
- **Lighting scenarios & blending**: `grid-sky-on` (`Default`) vs `scenario-cool` (`Cool`) differs
  by mean 59.23 (worst 198, 7431 pixels > 8); `scenario-cool` vs `scenario-blend-05` differs by
  mean 30.06 (worst 180, 7196 pixels > 8); `scenario-blend-05` vs `scenario-blend-08` differs by
  mean 12.21 (worst 62, 5480 pixels > 8).

### Note on disk streaming + L2 scenario blending

`l2-streaming` tests GPU and disk streaming with L2 bands, sky occlusion, rendering layers, and
full scenario switching (`Default` -> `Cool`, with `loadMaxCellsPerFrame = true` so all 8 cells
settle deterministically), while keeping `supportProbeVolumeScenarioBlending = false`. In URP 17 /
Core RP 17.0.4 (`ProbeReferenceVolume.Streaming.cs`), disk streaming for the second blending state
(`streamSharedData == false`) does not advance the scratch-buffer write pointer past the shared-data
region before reading L2 optional data, while `ProbeVolumeScratchBufferPool` places `_L2_0Offset`
after the shared-data region, causing uninitialized scratch bytes to enter the blended L2 textures
in the Editor itself. Scenario blending itself is measured and exact in both `l1-pixel` and
`l2-pixel`.

## Result

Measured in the Unity 6000.0.71f1 Editor (Linux, OpenGL Core, NVIDIA driver; two byte-identical
captures per profile): Unbound on OpenGL Core matches every value row across all five profiles
(`l1-pixel` 25/25, `l2-pixel` 25/25, `l2-vertex` 17/17, `l1-mixed` 17/17, `l2-streaming` 19/19)
and draws every image within at most 1/255 channel rounding (mean 0.00, 0 pixels over 8; see
`image_limits.json`).

Measured in the Unity 6000.0.71f1 Editor on macOS arm64 (Metal, Apple Silicon; two byte-identical
captures per profile under `Reference/unity-6000.0.71f1/metal/<profile>/`): Unbound on Metal
matches every value row across all five profiles (`l1-pixel` 25/25, `l2-pixel` 25/25, `l2-vertex`
17/17, `l1-mixed` 17/17, `l2-streaming` 19/19) and draws all 50 images within at most 1/255
channel rounding (`mean <= 0.0007`, `worst <= 1`, `0` pixels over 8; `layers-*` exact `0/0/0` on
`l1-pixel`, `l2-pixel`, `l2-vertex`, and `l2-streaming`; see `image_limits-metal.json`). On
`l2-streaming`, `ApvModesProbe` keeps a single camera active during disk-streaming settle frames
so Core RP 17.0.4's single double-buffered `CellStreamingScratchBuffer` (`maxSHChunkCount == 1`)
is not wrapped across all seven cameras in one frame on Metal.

Unmeasured here: disk-streamed L2 scenario blending (Core RP 17.0.4 scratch-offset bug above),
probe occlusion (`USE_APV_PROBE_OCCLUSION`), GPU pool eviction/defragmentation under a smaller
memory budget than the scene, Shader Graph and VFX Graph lit APV outputs, Vulkan devices,
and non-6000.0 release families.

## Usage

```bash
python3 tests/projects/apvmodes/bake.py create
python3 tests/projects/apvmodes/bake.py bake --label b1
python3 tests/projects/apvmodes/run.py record --profile l2-pixel --label r1
python3 tests/projects/apvmodes/run.py record --profile l2-pixel --label r2
python3 tests/projects/apvmodes/run.py publish --profile l2-pixel r1 r2
python3 tests/projects/apvmodes/run.py gate
```
