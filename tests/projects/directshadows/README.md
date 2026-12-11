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
- `direct_two_dir_standard.png`: two directional shadowed lights (`ForwardBase` + `ForwardAdd`)
  on `Standard`.
- `direct_soft_custom_color.png`: `Probe/CompactColorDiffuse` surface shader declaring
  `_Color("Color",COLOR)=(0.5,0.5,0.5,1.0)` and `Fallback "Mobile/VertexLit"`, tinting the
  material via `Material.color` with zero errors.
- `control_no_shadows.png`: `LightShadows.None` control.
- `control_no_receive.png`: `Renderer.receiveShadows = false` on the ground plane control.
- `control_no_cast.png`: `ShadowCastingMode.Off` on the cube caster control.
- `events.txt`: records `UNITY_NO_SCREENSPACE_SHADOWS` define state, `LightEvent` execution
  (`BeforeShadowMap`/`AfterShadowMap` fire; `BeforeScreenspaceMask`/`AfterScreenspaceMask` do
  not), `CameraEvent.BeforeDepthTexture`/`AfterDepthTexture` (`0` when `DepthTextureMode.None`,
  `1` control when `DepthTextureMode.Depth`), `Material.color` initial/updated values, and error
  count (`0`).

## Running and recording

Run the engine gate against the committed Unity references (artifacts go under
`$XDG_CACHE_HOME/unbound/validation/runs/directshadows/`):

```sh
python3 tests/projects/directshadows/run.py gate --release 6000.0.71f1
```

Record and publish Unity `6000.0.71f1` Editor references (two independent byte-identical repeats
per backend, on private project copies):

```sh
python3 tests/projects/directshadows/run.py record --release 6000.0.71f1 --label rec
python3 tests/projects/directshadows/run.py publish --release 6000.0.71f1 --label rec --overwrite
```
