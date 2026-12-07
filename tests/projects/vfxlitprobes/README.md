# vfxlitprobes

Visual Effect Graph lit outputs (`Output Particle URP Lit Quad`, opaque and alpha-blended sorted;
`Output Particle URP Lit Mesh`; `Output ParticleStrip URP Lit Quad`; and `Output Particle
ShaderGraph Quad` with a URP Lit Shader Graph) illuminated by baked Light Probes
(`LightProbeUsage.BlendProbes`, `Off`, `probeAnchor`, `CustomProvided`, `UseProxyVolume`,
`GraphicsSettings.lightProbeOutsideHullStrategy` controls, and
`LightmapSettings.lightProbes = null` / `RenderSettings.ambientMode` fallback) and by baked
Adaptive Probe Volumes (`PROBE_VOLUMES_L1`, `PROBE_VOLUMES_L2`, `EVALUATE_SH_VERTEX`,
`ProbeVolumesOptions`, and APV rendering layers), drawn by the Unity 6000.0.71f1 Editor (URP 17,
OpenGL Core) and by Unbound from the same baked scenes.

## Graphs and scenes

`Assets/Editor/Authoring/VfxLitProbesSetup.cs` authors all graphs, the two-submesh `Wedge.asset`,
the URP Lit Shader Graph `LitWhite.shadergraph` (`m_SupportVFX = true`), and both scenes (`bake.py
create`):

- `LitQuadWide`, `LitQuadCompact`: opaque matte white `Output Particle URP Lit Quad` (no base color
  map, smoothness 0, metallic 0).
- `LitQuadAlpha`: alpha-blended sorted (indirect draw) matte white `Output Particle URP Lit Quad`.
- `LitMeshWide`, `LitMeshCompact`: opaque matte white `Output Particle URP Lit Mesh` (`Wedge.asset`).
- `LitStripWide`: opaque matte white `Output ParticleStrip URP Lit Quad` (1 strip of 16 particles
  spanning the room).
- `LitGraphWide`, `LitGraphCompact`: opaque matte white `Output Particle ShaderGraph Quad` using
  `LitWhite.shadergraph`.
- `Assets/Scenes/LightProbes.unity`: a room with dark flat ambient (`0.06, 0.06, 0.06`), vivid baked
  red (left), blue (right), and green (top) point lights, and a 5x3x3 `LightProbeGroup` (45 probes),
  baked with `m_LightProbeSystem = 0`.
- `Assets/Scenes/ProbeVolumes.unity`: two adjacent chambers separated by a thin rendering-layer
  divider (`RoomA` = bit 0, roofed, red wall and red baked point light; `RoomB` = bit 1, open to sky,
  green wall, blue baked point light, and baked directional sun) with a global `ProbeVolume` and
  `ProbeVolumes Baking Set.asset` (`useRenderingLayers = true`), baked in the Vulkan Editor with
  `m_LightProbeSystem = 1`.

`bake.py bake` bakes both scenes and commits the resulting 25 authored files under
`Authored/unity-6000.0.71f1/baked`.

## Profiles and controls

`run.py` copies `Capture/` (`VfxLitProbesRunner.cs`, `VfxLitProbesProbe.cs`) into the assembled
private copy at `Assets/VfxLitProbesCapture/` and patches `Assets/Settings/ProbeURP.asset` and
`ProjectSettings/EditorBuildSettings.asset` per profile:

| Profile | Scene | Light Probe System | SH Bands | SH Eval Mode | Reference |
|---|---|---|---|---|---|
| `lightprobes` | `LightProbes.unity` | Light Probes (`0`) | — | PerPixel | 36 values + 19 PNGs |
| `apv-l1` | `ProbeVolumes.unity` | Adaptive Probe Volumes (`1`) | L1 | PerPixel | 24 values + 13 PNGs |
| `apv-l2` | `ProbeVolumes.unity` | Adaptive Probe Volumes (`1`) | L2 | PerPixel | 24 values + 13 PNGs |
| `apv-l2-vertex` | `ProbeVolumes.unity` | Adaptive Probe Volumes (`1`) | L2 | PerVertex | 24 values + 13 PNGs |

Each profile's canonical reference under `Reference/unity-6000.0.71f1/<profile>/` was published from
two independent byte-identical Linux OpenGL Core Editor captures. Canonical macOS arm64 Metal
references under `Reference/unity-6000.0.71f1/metal/<profile>/` were published from two independent
byte-identical macOS arm64 Metal Editor captures per profile; Unbound on Metal matches all 108/108
values and all 58/58 images pixel-for-pixel (`0.00/0/0`; see `image_limits-metal.json`).

### Light Probes (`lightprobes`)

- **Defaults**: freshly added `VFXRenderer` starts with `lightProbeUsage = Off`,
  `reflectionProbeUsage = Off`, and `probeAnchor = null`.
- **Moving gradient (`lp-quad-move`, `lp-mesh-move`)**: `BlendProbes` tracks the baked probe
  gradient across left (red, mean RGB `255, 154, 104`), center (green, `204, 252, 188`), and right
  (blue, `115, 186, 255`); `Off` controls (`lp-quad-off`, `lp-mesh-off`, `lp-graph-off`) stay flat
  dark ambient (`14, 14, 14`).
- **`probeAnchor` (`lp-quad-anchor`)**: emitter placed in the red left half with `probeAnchor` in
  the blue right half renders blue (`115, 186, 255`).
- **`CustomProvided` (`lp-quad-custom`)**: `VFXRenderer` draws through its own output property
  sheets rather than `Renderer.SetPropertyBlock`, so `CustomProvided` binds zero SH (black) rather
  than the ambient probe.
- **`UseProxyVolume` (`lp-quad-lppv`)**: URP 17 falls back to `BlendProbes` even when a
  `LightProbeProxyVolume` component is attached.
- **Outside probe AABB (`lp-quad-outside`)**: under the 6000.0 default
  `GraphicsSettings.lightProbeOutsideHullStrategy = kLightProbeUseAmbientProbe` (frame 5), an
  emitter outside the probe AABB receives the ambient probe (`14, 14, 14`); switching to
  `kLightProbeSearchTetrahedralHull` (frame 10) projects onto the outer tetrahedral hull (`255, 80, 67`).
- **No-probes ambient fallback (frame 20)**: setting `LightmapSettings.lightProbes = null` and flat
  magenta `RenderSettings.ambientLight` shifts `lp-quad-move` and `lp-quad-off` to magenta
  (`191, 11, 179`).
- **Outputs & paths**: Forward and Deferred (`lp-quad-deferred`), `Output Particle URP Lit Mesh`
  (`lp-mesh-move`), `Output ParticleStrip URP Lit Quad` (`lp-strip`), `Output Particle ShaderGraph
  Quad` URP Lit (`lp-graph-blend`), and sorted alpha-blended `Output Particle URP Lit Quad`
  (`lp-alpha`).

### Adaptive Probe Volumes (`apv-l1`, `apv-l2`, `apv-l2-vertex`)

- **Spatially varying per-particle APV**: particles spanning both baked chambers sample red APV
  cells on the left (`247, 82, 75`) and blue/green cells on the right (`199, 211, 245`) across
  Forward (`apv-quad-forward`), Forward+ (`apv-quad-fplus`), Deferred (`apv-quad-deferred`),
  `Output Particle URP Lit Mesh` (`apv-mesh-forward`, `apv-mesh-deferred`), `Output ParticleStrip
  URP Lit Quad` (`apv-strip-forward`), `Output Particle ShaderGraph Quad` URP Lit
  (`apv-graph-forward`), and alpha-blended sorted quads (`apv-alpha-forward`).
- **Off & options controls**: `ProbeVolumesOptions.intensityMultiplier = 0` (`apv-quad-zero-ctrl`)
  removes APV illumination (`11, 14, 19`), and `worldOffset = (1.5, 0, 0)` with
  `intensityMultiplier = 0.6` (`apv-quad-options`) shifts and scales the sampled lighting.
- **`lightProbeUsage = Off` under APV (`apv-quad-lp-off`)**: matches `BlendProbes` in URP 17 when
  `PROBE_VOLUMES_L1`/`PROBE_VOLUMES_L2` is globally active.
- **Rendering layers (`apv-layers`)**: matched masks (frame 5) vs swapped masks (frame 10) across
  the chamber divider visibly change the sampled APV lighting.
- **SH bands and eval mode**: `apv-l1` vs `apv-l2` differs across every non-zero APV shot;
  `apv-l2-vertex` (`EVALUATE_SH_VERTEX`) changes `apv-graph-forward` (URP Lit Shader Graph declares
  `EVALUATE_SH_VERTEX`) while built-in VFX Lit outputs stay per-pixel.

## Usage

```bash
python3 tests/projects/vfxlitprobes/bake.py create
python3 tests/projects/vfxlitprobes/bake.py bake --label b1
python3 tests/projects/vfxlitprobes/run.py record --profile lightprobes --label lp1
python3 tests/projects/vfxlitprobes/run.py record --profile lightprobes --label lp2
python3 tests/projects/vfxlitprobes/run.py publish --profile lightprobes lp1 lp2
python3 tests/projects/vfxlitprobes/run.py gate
```
