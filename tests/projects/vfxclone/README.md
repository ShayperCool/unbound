# vfxclone

Parity probe for cloning (`Object.Instantiate`) GameObjects with `VisualEffect` and `VFXRenderer`, including serialized `Renderer` properties and 2D URP sorting order.

## Unity 6000.0 documentation

- `Object.Instantiate` (`https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Object.Instantiate.html`): clones the original object and its components.
- `VFXRenderer` (`https://docs.unity3d.com/6000.0/Documentation/ScriptReference/VFX.VFXRenderer.html`): inherits `Renderer`, including `sortingLayerID`, `sortingOrder`, `rendererPriority`, `renderingLayerMask`, `lightProbeUsage`, `reflectionProbeUsage`, `probeAnchor`, and `enabled`.
- `Renderer.sortingLayerID` (`https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Renderer-sortingLayerID.html`): unique ID of the sorting layer (0 is `Default`).

## What it measures

1. **Prefab & scene cloning values (`clone/*`)**:
   - `clone/prefab_active`: active prefab instantiated, stopped, and inspected (`sortingLayerID`, `sortingOrder`, `rendererPriority`, `renderingLayerMask`, `lightProbeUsage`, `reflectionProbeUsage`, internal child `probeAnchor` remapping, `enabled`, `sharedMaterials.Length`).
   - `clone/prefab_inactive`: prefab instantiated under an inactive parent (before `OnEnable` runs).
   - `clone/prefab_disabled`: prefab with `VisualEffect.enabled = false` and `VFXRenderer.enabled = false`.
   - `clone/scene_clone`: runtime scene `VisualEffect` + `VFXRenderer` cloned with custom sorting/priority/mask/probe settings and an external `probeAnchor`.
   - `clone/scene_ren_off`: active scene object with `VisualEffect.enabled = true` and `VFXRenderer.enabled = false` cloned.
2. **2D URP visual sorting & control (`draw-*`)**:
   - `draw-prefab_front-f008.png`: instantiated pooled prefab (`Objects`, `sortingOrder = 95`), stopped, moved to the camera, and played over an `Objects` order-0 occluder sprite. Particles draw in front of the occluder.
   - `draw-control_behind-f008.png`: control — same prefab clone explicitly reset to `Default` (`sortingLayerID = 0`), `sortingOrder = 0`. Particles are occluded behind the `Objects` order-0 sprite.
   - `draw-scene_clone_front-f008.png`: runtime clone of a scene `VisualEffect` (`Objects`, `sortingOrder = 5`) over the `Objects` order-0 occluder. Particles draw in front of the occluder.
