# shadowsampling

Measures `CommandBuffer.SetShadowSamplingMode` and `RenderTexture.SetShadowSamplingMode` against
the Unity 6000.0.71f1 Editor on OpenGL Core, Vulkan, and Metal.

## Coverage

- **Standalone `Graphics.ExecuteCommandBuffer`**: switching a bilinear `Shadowmap` RT (`2x1` with
  depths `0.25` and `0.75`) to `ShadowSamplingMode.RawDepth` switches `filterMode` to `Point` and
  samples raw stored depth (`5/20`) through regular samplers (and through comparison samplers on
  OpenGL Core and Vulkan; on Metal, `Reference/unity-6000.0.71f1/metal.jsonl`, comparison samplers
  continue hardware comparison with the updated `Point` filter mode, returning `20/20`), then
  restores `CompareDepths` and `Bilinear` after the buffer finishes.
- **Mid-buffer toggle**: `CompareDepths -> RawDepth -> CompareDepths` in one buffer switches
  modes and leaves `filterMode == Point`.
- **`RawDepth` to `CompareDepths`**: a depth-only RT created with `ShadowSamplingMode.RawDepth`
  switches cleanly to `CompareDepths` inside a command buffer and compares in hardware.
- **Temporary RTs**: `GetTemporaryRT` with `ShadowSamplingMode.CompareDepths` toggled by property
  name ID.
- **`LightEvent.AfterShadowMap`**: `SetShadowSamplingMode(BuiltinRenderTextureType.CurrentActive,
  ShadowSamplingMode.RawDepth)` copies raw shadow-map depth and restores comparison sampling so
  the Built-in RP screen-space shadow pass retains lit/shadowed contrast.
- **Custom SRP**: `ScriptableRenderContext.ExecuteCommandBuffer` keeps `RawDepth` and `Point`
  active after `Submit()` instead of restoring at buffer end.
- **Direct API & diagnostics**: `RenderTexture.SetShadowSamplingMode` before and after `Create()`,
  warning when transitioning a created `ShadowSamplingMode.None` RT to `RawDepth`/`CompareDepths`,
  warning on a color+depth RT, `CompareDepths -> None` behavior, and `Texture2D` PPtr cast error.

## Commands

    python3 tests/projects/shadowsampling/run.py native --label <L> [--device vulkan|metal]
    python3 tests/projects/shadowsampling/run.py publish <L-1> <L-2> [--device vulkan|metal]
    python3 tests/projects/shadowsampling/run.py check [--device vulkan|metal]
