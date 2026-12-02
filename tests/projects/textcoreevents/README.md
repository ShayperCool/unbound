# textcoreevents

Measures Unity 6000.0.71f1 Editor behaviour for:
- `UnityEngine.TextCore.Text.FastAction`, `FastAction<A>`, `FastAction<A, B>`, `FastAction<A, B, C>` (registration order, duplicate suppression, null argument errors, self-removal during `Call()`, removal/re-add).
- `UnityEngine.TextCore.Text.TextEventManager` (all 12 static `FastAction` event fields and `ON_*` dispatch methods, including null object arguments).
- `UnityEngine.TextCore.Text.TextResourceManager` (`AddFontAsset` registration, rename/family re-keying, and unnamed `hashCode == 0` family fallback, `TryGetFontAssetByFamilyName` default Regular style when `styleNameHashCode == 0`, pre-rebuild destroyed-asset lookup retention, `RebuildFontAssetCache` and `ClearFontAssetGlyphCache` lookup rebuild, destroyed-asset pruning, and `FONT_PROPERTY_EVENT` notification).
- `UnityEditor.TextCore.LowLevel.FontEngineEditorUtilities.SetAtlasTextureIsReadable` (toggling `isReadable` on RGBA32 and Alpha8 textures while preserving pixel data and enabling `Reinitialize`, plus end-to-end `FontAsset.ClearFontAssetData(false)` on a same-size unreadable atlas and `ClearFontAssetData(true)` on an unreadable atlas texture).
- `UnityEditor.AnimationMode` playback mode (`InAnimationPlaybackMode`, `StartAnimationPlaybackMode`, `StopAnimationPlaybackMode`, `onAnimationPlaybackStart`, `onAnimationPlaybackStop`) and lifecycle events (`onAnimationModeStop` including unstarted-driver `StopAnimationMode`, `onAnimationSampleEnd`).

## Reference

`Reference/unity-6000.0.71f1/values.jsonl` was published from two independent agreeing Unity 6000.0.71f1 Linux GPU Editor captures.

## Running

```bash
python3 tests/projects/textcoreevents/run.py gate
```
