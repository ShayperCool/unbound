# textcorepropertydrawer

Measures `UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities` and
`UnityEditor.TextCore.Text.GlyphProxy` against Unity 6000.0.71f1:

- `GlyphProxy` default fields and field assignment
- `s_RefreshGlyphProxyLookup` initial state (`false`, not auto-cleared by lookup reads), `RefreshGlyphProxyLookup` (in-place update when cached, no-op when uncached), and `ClearGlyphProxyLookups` cache invalidation
- `GetGlyphProxyLookupDictionary` on `FontAsset`, `SpriteAsset`, custom `ScriptableObject` with `m_GlyphTable`, missing table, duplicate glyph indices, same-target vs distinct `SerializedObject` reference identity, and `null`
- `GetGlyphRectFromGlyphSerializedProperty`, `GetGlyphMetricsFromGlyphSerializedProperty`, and `GetGlyphProxyFromSerializedProperty` on valid, sub-property, missing-field, and `null` properties
- `TryGetAtlasTextureFromSerializedObject` across `FontAsset`, `SpriteAsset`, custom `ScriptableObject`, in-range/out-of-range/negative/null slots, and `null`
- `TryGetMaterial` across all `GlyphRenderMode` families (SDF/DEFAULT, bitmap/raster, color), `_GradientScale = m_AtlasPadding + 1`, cached preview material reuse, custom `ScriptableObject`, missing `m_AtlasRenderMode`, and `null`
