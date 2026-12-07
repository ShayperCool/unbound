# brgcrossfade

Measures `BatchRendererGroup` `BatchDrawCommandFlags.LODCrossFadeKeyword` (`LOD_FADE_CROSSFADE`
keyword activation and `unity_LODFade` unpacking in camera and shadow passes) and
`BatchFilterSettings` / `BatchCullingOutput` filtering and sorting edge cases on Unity 6000.0.71f1
(OpenGL Core and Vulkan):

- `crossfade_shader` / `crossfade_global_on`: `LOD_FADE_CROSSFADE` active/inactive and packed
  `snorm8` `unity_LODFade` values (`+64`, `-64`, `+127`, keyword-only, packed-only, and global
  keyword override control).
- `crossfade_urp_lit` / `crossfade_quality_off`: `Universal Render Pipeline/Lit` dithered cubes
  and shadows with `LODCrossFadeKeyword | LODCrossFadeValuePacked` vs control without keyword and
  `QualitySettings.enableLODCrossFade = false`.
- `filter_batch_layer`: `BatchFilterSettings.batchLayer` vs `FilteringSettings.batchLayerMask`.
- `filter_priority`: `BatchFilterSettings.rendererPriority` with `SortingCriteria.RendererPriority`
  against other BRG commands and an ordinary `MeshRenderer`.
- `filter_scene_mask_*`: `BatchFilterSettings.sceneCullingMask` vs `Camera.overrideSceneCullingMask`.
- `filter_motion_none` / `filter_motion_exclude` / `filter_motion_exclude_disabled` /
  `filter_motion_pass`: `BatchFilterSettings.motionMode`, `BatchDrawCommandFlags.HasMotion`, and
  material `MotionVectors` pass state with `FilteringSettings.excludeMotionVectorObjects` and
  `PerObjectData.MotionVectors`.
- `shadow_*`: `BatchFilterSettings.staticShadowCaster` vs `ShadowObjectsFilter`,
  `ShadowDrawingSettings.batchLayerMask`, `ShadowDrawingSettings.useRenderingLayerMaskTest`, and
  `LODCrossFadeKeyword` in `ShadowCaster`.
- `indirect_sorting`: `BatchDrawCommandIndirect` with `BatchDrawCommandFlags.HasSortingPosition`.
