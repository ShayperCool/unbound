# Metal SparseTexture, Tiled Render Target Storage, and LockBufferForWrite

Unity 6000.0.71f1, macOS arm64 Metal (Apple M2 Pro, `Assets/Scripts/MetalSparseProbe.cs`).
On non-macOS hosts, `run.py unbound` prints not applicable and exits 0.

## What is measured

* **`SparseTexture` formats, tile sizes, minimum size, mips, and unloaded sampling** (`sparse.*`):
  - `SystemInfo.supportsSparseTextures` (`true`), `SystemInfo.IsFormatSupported(fmt, GraphicsFormatUsage.Sparse)` across 28 `GraphicsFormat` values, 14 `TextureFormat` values (including `DXT1Crunched`), and `DefaultFormat.LDR`/`HDR`.
  - Exact Metal 16 KiB tile dimensions per texel size: 1 byte `128x128`, 2 bytes `128x64`, 4 bytes `64x64`, 8 bytes `64x32`, 16 bytes `32x32`.
  - Minimum texture size check remains 64 KiB (`SparseTexture creation failed. The minimum size in bytes of a SparseTexture is 64KB.`), with refused textures yielding `null` (`isCreated == false`).
  - Mipmap counts (`1`, `2`, `3` on `256x256`).
  - Unloaded-tile GPU sampling via `Graphics.Blit` + `ReadPixels`: `(0,0,0,0)` for RGBA/BGRA/RGBAHalf/RGBAFloat and `(0,0,0,255)` for `R8_UNorm`.
  - Note: Calling `UpdateTile`/`UnloadTile` or creating a mip tail (`mipCount = -1`) in Unity 6000.0.71f1 macOS Metal aborts the Editor at shutdown with a Metal command encoder assertion and leaves tiles unmapped in the Editor; tile upload/unload and mip-chain behavior are verified on Unbound in unit tests (`GraphicsGapsTests.MetalSparseTextureUses16KiBTilesAndChecks64KiBMinimum`) and Linux `graphicsgaps`.
* **`SystemInfo.GetTiledRenderTargetStorageSize`** (`tiled.*`):
  - `SystemInfo.maxTiledPixelStorageSize` (`64`) and `GetTiledRenderTargetStorageSize(format, sampleCount)` across 27 color, packed, float, depth, depth-stencil, stencil, compressed, and `None` formats and sample counts `1, 2, 4, 8, 0, -1` (`blockSize * sampleCount`).
* **`GraphicsBuffer.LockBufferForWrite` edge cases on Metal** (`lock.*`):
  - `GetData` while locked (full buffer and partial slice) reads live uncommitted writes.
  - Zero-count locks at offsets `0`, `7`, and `8` (`offset == bufLen` logs `Assert: Assertion failed on expression: 'offset < bufLen'`).
  - Double `LockBufferForWrite` without `UnlockBufferAfterWrite` and relocking after a negative `countWritten` unlock log `Assert: Calling BeginWrite before EndWrite` while preserving prior writes.

```bash
python3 tests/projects/metalsparse/run.py editor --release 6000.0.71f1 --label <label>
python3 tests/projects/metalsparse/run.py publish --release 6000.0.71f1 --label <label>
python3 tests/projects/metalsparse/run.py unbound --release 6000.0.71f1
```

Contracts:
- [SparseTexture](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SparseTexture.html)
- [SystemInfo.GetTiledRenderTargetStorageSize](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/SystemInfo.GetTiledRenderTargetStorageSize.html)
- [GraphicsBuffer.LockBufferForWrite](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GraphicsBuffer.LockBufferForWrite.html)
