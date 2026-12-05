# Texture2D writer GPU visibility on sources and clones

Measures GPU and CPU visibility of unapplied `SetPixels32`, `SetPixelData` (`byte[]` and
`NativeArray<byte>`), `LoadRawTextureData` (`byte[]` and `NativeArray<byte>`), and `ReadPixels`
(`recalculateMipMaps: true` and `false`) writes on mipmapped `Texture2D` sources and their
`Object.Instantiate` clones, including controls with an active `GetPixelData<Color32>(0)` view.

```bash
python3 tests/projects/assetclonewriters/run.py record --label r1
python3 tests/projects/assetclonewriters/run.py record --label r2
python3 tests/projects/assetclonewriters/run.py publish r1 r2
python3 tests/projects/assetclonewriters/run.py gate
```

## Measured behavior (Unity 6000.0.71f1, Linux OpenGLCore)

`Reference/unity-6000.0.71f1/values.jsonl` records 406 values (plus `complete`) from two
byte-identical NVIDIA GPU Editor captures:

- Once a `Texture2D` has GPU storage, unapplied writes through `SetPixels32`, `SetPixelData`,
  `LoadRawTextureData`, and `ReadPixels` update CPU storage while leaving the source texture's GPU
  texels unchanged across all mips until `Apply(false)`.
- `Object.Instantiate` immediately uploads the source's retained CPU snapshot (including unapplied
  edits from all four writers, `ReadPixels` mipmap recalculation when requested, and edits made
  while a `GetPixelData` view is active) into independent GPU storage on the clone while keeping
  the source's GPU texels unchanged.
- Subsequent unapplied writes on the clone update only the clone's CPU storage until
  `clone.Apply(false)`, leave the source's CPU and GPU storage untouched, and destroying the clone
  leaves the source intact so a later `source.Apply(false)` publishes the source's pending writes.
