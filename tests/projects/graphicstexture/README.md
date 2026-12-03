# graphicstexture

`GraphicsTexture`, `GraphicsTextureDescriptor`, `Texture.graphicsTexture`, `GraphicsTexture.active`,
and the `Graphics` `GraphicsTexture` and `BlitMultiTap` overloads (`SetRenderTarget`, `CopyTexture`,
`ConvertTexture`, `Blit`, `BlitMultiTap`), measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/GraphicsTextureProbe.cs`; two byte-identical Linux GPU batch Editor captures in
`Reference/unity-6000.0.71f1/`). Tolerance `1e-3`.

* `desc.*`: `new GraphicsTextureDescriptor()` vs `default(GraphicsTextureDescriptor)` defaults.
* `standalone.*`: Standalone `GraphicsTexture` creation (`Tex2D`, `Tex2DArray`, `Cube`, `mipCount = 0`),
  `state`, `descriptor`, and `ArgumentException` validation (`arrayLength = 1` on `Tex2D`, zero
  descriptor, `RandomWriteTarget` + MSAA).
* `dispose.*`: `Dispose()` invalidation (`NullReferenceException` on `state`, `descriptor`, double
  `Dispose`) and warning/clearing when disposing `GraphicsTexture.active`.
* `tex2d.*`, `rt.*`, `texArr.*`, `cubemap.*`, `tex3d.*`: `Texture.graphicsTexture` across texture
  subclasses (fresh managed wrapper per call, uncreated/released `RenderTexture` `Constructed` state
  and `InvalidOperationException` on `descriptor`).
* `active.*`, `setRt.*`: `GraphicsTexture.active` <-> `RenderTexture.active` synchronization,
  standalone RT `GL.Clear` + `ReadPixels`, non-RT warning/clearing, and `Graphics.SetRenderTarget`
  across 2D, 2DArray slices, Cubemap faces, `null`, and non-RT `ArgumentException`.
* `copy.*`, `convert.*`: All four `Graphics.CopyTexture(GraphicsTexture, ...)` overloads (whole,
  slice, mip, region, null error) and both `Graphics.ConvertTexture(GraphicsTexture, ...)` overloads
  (2D->2D, 2D->2DArray slice, RT-destination error).
* `blit.gt.*`: All seven `Graphics.Blit(Texture, GraphicsTexture, ...)` overloads (plain, scale/offset,
  material all passes / single pass / `destDepthSlice`, array slice copy, scale/offset slice).
* `blitMt.*`: All four `Graphics.BlitMultiTap` overloads (`RenderTexture` and `GraphicsTexture`,
  with and without `destDepthSlice`), exact `TEXCOORD0..3` UV offsets, single-offset channel zeroing,
  4-tap sampling, and multi-pass material execution.

    python3 tests/projects/graphicstexture/run.py record --label L   # twice, then publish
    python3 tests/projects/graphicstexture/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/graphicstexture/run.py gate
