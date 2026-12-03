# lightlayershadowcull

`Light.layerShadowCullDistances` API semantics and directional/local shadow caster culling in the
Built-in RP and a minimal SRP, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/LightLayerShadowCullProbe.cs`, `Assets/Scripts/ShadowCullSrpAsset.cs`; two
byte-identical Linux GPU batch Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `1e-4`.

* `api.*`: default 32 zeros, getter/setter copy isolation, 32-float round-trip including positive,
  zero, and negative values, `ArgumentException` and exact message for lengths 1/31/33 without
  mutating existing state, `null` and empty array reset to all zeros, `Object.Instantiate` leaving
  the clone at all zeros, `MissingReferenceException` on a destroyed `Light`, and
  `Camera.TryGetCullingParameters` mapping for `0`, positive, negative, and `NaN` layer distances.
* `builtin.vis.*`: regular camera visibility controls under `Camera.layerCullDistances` (planar
  AABB vs sphere radius at `10.9`, spherical center-only at `14.5` vs `16.5`, negative planar `-5`,
  and negative spherical `-12`).
* `builtin.dir.*`: four `ShadowsOnly` cube casters (`A`, `B` on layer 8; `C` on layer 9; `D` on
  layer 10 with wide Z extent `[11..17]` and spherical center distance `15.66` vs `center - radius`
  `12.49`) under a downward directional light, measuring rendered shadow presence on a white ground
  plane for: default, `light.layerShadowCullDistances` alone, `camera.layerCullDistances` alone,
  `min(cam, light)` in both orders, zero fallback, planar AABB extent boundary (`12.0`, `10.9`,
  `10.5`), spherical center-only boundary (`14.5` vs `16.5`) for both light and camera distances,
  negative planar (`-5`) and negative spherical (`-12`) for both light and camera distances,
  mixed-sign spherical (`cam=12, light=-20`), `NaN` in light vs camera distances, clear via `null`,
  and 4-cascade control.
* `builtin.drawMesh.*`: Built-in RP `Graphics.DrawMesh` shadow caster controls (default,
  `lightOnly`, `camOnly`).
* `builtin.spot.*`, `builtin.point.*`: Spot and Point light controls confirming
  `Light.layerShadowCullDistances` is ignored for local lights while `Camera.layerCullDistances`
  still culls their shadow casters.
* `srp.dir.*`, `srp.spot.*`, `srp.point.*`: `CullingResults.GetShadowCasterBounds` in a minimal
  `RenderPipeline` across the same directional, spot, and point cases plus `paramOverride`
  (`ScriptableCullingParameters.SetLayerCullingDistance`), `postCullMutate` (mutating
  `Camera.layerCullDistances` after `Cull`), and full-cull (`none`).
* `srp.draw.*`, `srp.drawMesh.*`: `ScriptableRenderContext.CullShadowCasters` +
  `CreateShadowRendererList` + `CommandBuffer.DrawRendererList` rendered shadow-caster footprint
  checks for `MeshRenderer` and `Graphics.DrawMesh` casters across default, `lightOnly`,
  `minCamSmaller`, planar (`12.0`, `10.9`, `10.5`), spherical (`14.5`, `16.5` for light and camera),
  `paramOverride`, and `postCullMutate` cases.

    python3 tests/projects/lightlayershadowcull/run.py record --label L   # twice, then publish
    python3 tests/projects/lightlayershadowcull/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/lightlayershadowcull/run.py gate
