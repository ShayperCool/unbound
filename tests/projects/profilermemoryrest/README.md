# Extended Sprite and Material Profiler memory

This probe extends `tests/projects/spritememory` and `tests/projects/materialmemory` for `Profiler.GetRuntimeMemorySizeLong` on Unity 6000.0.71f1 without changing the existing canonical references. [Profiler.GetRuntimeMemorySizeLong](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Profiling.Profiler.GetRuntimeMemorySizeLong.html)

## Coverage

- **Sprites**:
  - `Sprite.Create` with `generateFallbackPhysicsShape: true` (`FullRect` and `Tight`, single and multi-path outlines), `Object.Instantiate` clones, and `Sprite.OverridePhysicsShape` (set and clear). [Sprite.Create](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Sprite.Create.html), [Sprite.OverridePhysicsShape](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Sprite.OverridePhysicsShape.html)
  - Secondary textures configured on `Sprite.Create` (0 to 3 entries, short and >31-byte names) and on imported sprites (`TextureImporter` secondary textures), plus clones and camera drawing.
  - Low-level `SpriteDataAccessExtensions` writes (`SetVertexCount` including 0, `SetVertexAttribute` for Position, TexCoord0, Normal, Tangent, Color, TexCoord1 and BlendWeight, `SetIndices` grow and shrink, `SetBindPoses` grow and shrink, `SetBones` grow and shrink, camera draw, cloning, and `Sprite.OverrideGeometry` after extra channels). [SpriteDataAccessExtensions](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/U2D.SpriteDataAccessExtensions.html)
  - Imported `Sprite` assets (`AssetDatabase.LoadAssetAtPath<Sprite>` and `LoadAllAssetsAtPath`) in Single and Multiple mode, `FullRect` and `Tight`, with fallback physics shapes and secondary textures, plus draws and clones.
- **Materials**:
  - Property write histories across floats, integers, vectors, colors, matrices, textures, texture offsets/scales, `RenderTextureSubElement` bindings, `_ST` vector writes, constant buffers, compute buffers, and float/vector/matrix arrays (including resizing an existing array) in forward and reverse type order, plus writing a different type under an already-declared property name.
  - Keyword reservations (`EnableKeyword`, `DisableKeyword` for declared and undeclared keywords including >31-byte names, `LocalKeyword`, `enabledKeywords`), `SetShaderPassEnabled` grow/re-enable, and `SetOverrideTag`.
  - Shader replacement (`Material.shader = ...`) with and without active keywords, `CopyPropertiesFromMaterial` (initialized and pending targets), and `CopyMatchingPropertiesFromMaterial`.
  - Shaders with no `Properties` block, `Hidden/InternalErrorShader`, and texture-companion name collisions (`_T` with `_T_ST`).
  - Runtime material variants (`Material.parent`, overrides, `RevertPropertyOverride`, flattening, constructor and `Object.Instantiate` copies).
  - Imported `.mat` assets and material variant assets (`AssetDatabase.LoadAssetAtPath<Material>`, lazy initialization on first property query/read, writes, `RevertPropertyOverride`, `RevertAllPropertyOverrides`, keywords, and constructor/`Object.Instantiate` copies).

## Reference and gate

Two independently sealed 6000.0.71f1 Editor captures agree on all 167 keys for each graphics device (`Reference/unity-6000.0.71f1/{metal,opengl,vulkan}/values.jsonl`). Linux OpenGL Core and Vulkan references use `--backend opengl` / `--backend vulkan`.

```sh
python3 tests/projects/profilermemoryrest/run.py gate --release 6000.0.71f1
```
