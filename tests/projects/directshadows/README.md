# Direct directional shadows probe

Built-in Render Pipeline directional cast shadows when the active Graphics Tier disables
cascaded/screen-space shadow maps (`useCascadedShadowMaps: 0`, defining
`UNITY_NO_SCREENSPACE_SHADOWS`), together with compact uppercase `COLOR` ShaderLab property
parsing (`_Color("Color",COLOR)=(0.5,0.5,0.5,1.0)`).

## Cases

- `direct_soft_mobile.png`: `Mobile/Diffuse` ground and cube under a soft directional light with
  `QualitySettings.shadowCascades = 4` (clamped to a single direct shadow map with Bilinear
  comparison filtering).
- `direct_hard_mobile.png`: `Mobile/Diffuse` under a hard directional light (Point comparison
  filtering control).
- `direct_soft_standard.png`: `Standard` ground and cube under a soft directional light.
- `direct_soft_custom_color.png`: `Probe/CompactColorDiffuse` surface shader declaring
  `_Color("Color",COLOR)=(0.5,0.5,0.5,1.0)` and `Fallback "Mobile/VertexLit"`, tinting the
  material via `Material.color` with zero errors.
- `control_no_shadows.png`: `LightShadows.None` control.
- `control_no_receive.png`: `Renderer.receiveShadows = false` on the ground plane control.
- `control_no_cast.png`: `ShadowCastingMode.Off` on the cube caster control.
- `events.txt`: records `UNITY_NO_SCREENSPACE_SHADOWS` define state, `LightEvent` execution
  (`BeforeShadowMap`/`AfterShadowMap` fire; `BeforeScreenspaceMask`/`AfterScreenspaceMask` do
  not), `Material.color` initial/updated values, and error count (`0`).

## Recording references

Record Unity `6000.0.71f1` Editor references from a private copy (OpenGL Core and Vulkan, each
checked across two independent identical captures):

```sh
DIRECTSHADOWS_PROBE_OUT=/path/to/out \
    ~/Unity/Hub/Editor/6000.0.71f1/Editor/Unity -batchmode -force-vulkan \
    -projectPath /path/to/copy -executeMethod ProbeRunner.Record
```

Run Unbound on a private copy and compare:

```sh
DIRECTSHADOWS_PROBE_OUT=/tmp/directshadows \
    unbound run -p /path/to/copy --frames 10 --size 320x180 --no-watch --force-vulkan
diff -u tests/projects/directshadows/Reference/unity-6000.0.71f1/vulkan/events.txt /tmp/directshadows/events.txt
python3 tests/projects/particles/compare_images.py \
    tests/projects/directshadows/Reference/unity-6000.0.71f1/vulkan /tmp/directshadows
```
