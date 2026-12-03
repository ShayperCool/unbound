# lightlayershadowcull

`Light.layerShadowCullDistances` API semantics and directional/local shadow caster culling in the
Built-in RP and a minimal SRP, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/LightLayerShadowCullProbe.cs`, `Assets/Scripts/ShadowCullSrpAsset.cs`; two
byte-identical Linux GPU batch Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `1e-4`.

* `api.*`: default 32 zeros, getter/setter copy isolation, 32-float round-trip including positive,
  zero, and negative values, `ArgumentException` and exact message for lengths 1/31/33 without
  mutating existing state, `null` and empty array reset to all zeros, `Object.Instantiate` leaving
  the clone at all zeros, and `MissingReferenceException` on a destroyed `Light`.
* `builtin.dir.*`: four `ShadowsOnly` cube casters (`A`, `B` on layer 8; `C` on layer 9; `D` on
  layer 10 with wide Z extent `[11..17]` and spherical center distance `15.66` vs `center - radius`
  `12.49`) under a downward directional light, measuring rendered shadow presence on a white ground
  plane for: default, `light.layerShadowCullDistances` alone, `camera.layerCullDistances` alone,
  `min(cam, light)` in both orders, zero fallback, planar AABB extent boundary (`12.0` vs `10.5`),
  spherical center-only boundary (`14.5` vs `16.5`), negative planar (`-5`) and negative spherical
  (`-12`), clear via `null`, and 4-cascade control.
* `builtin.spot.*`, `builtin.point.*`: Spot and Point light controls confirming
  `Light.layerShadowCullDistances` is ignored for local lights while `Camera.layerCullDistances`
  still culls their shadow casters.
* `srp.dir.*`, `srp.spot.*`, `srp.point.*`: `CullingResults.GetShadowCasterBounds` in a minimal
  `RenderPipeline` across the same directional, spot, and point cases plus full-cull (`none`).
* `srp.draw.*`: `ScriptableRenderContext.CullShadowCasters` + `CreateShadowRendererList` +
  `CommandBuffer.DrawRendererList` rendered shadow-caster footprint check across default,
  `lightOnly`, `minCamSmaller`, planar boundary, and spherical boundary cases.

    python3 tests/projects/lightlayershadowcull/run.py record --label L   # twice, then publish
    python3 tests/projects/lightlayershadowcull/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/lightlayershadowcull/run.py gate
