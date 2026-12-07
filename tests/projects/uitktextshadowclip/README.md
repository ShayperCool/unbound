# UI Toolkit text-shadow blur, clipping and settings lifecycle

Stages the `uitk` fixture in a fresh cache directory with USS `text-shadow` rules and
`glyphraster/Assets/Resources/Sans.ttf`, then runs `Assets/Scripts/TextShadowClipProbe.cs`: twenty
cells (4 x 5 grid of 160 x 96 points, visible at both panel scale 1 and 1.25: `clip-1.png`,
`clip-1.25.png`), with each text element's resolved outline and layout in `clip.jsonl`.

Cases:
- USS `text-shadow` with `blur-radius` = 0px, 4px, 12px, 24px and zero offset (`uss-blur0`,
  `uss-blur4`, `uss-blur12`, `uss-blur24`), plus large positive/negative X/Y offsets (`uss-off-pos`,
  `uss-off-neg`), outline + blurred shadow (`uss-outline-shadow`), and `Button` / `TextElement`
  controls (`button-textel`).
- Varying font sizes (`size-small-14`, `size-large-64`) and SDF font assets with 5-texel vs
  18-texel atlas padding (`ttf-pad5-blur12`, `ttf-pad18-blur24`), showing that both vertex quad
  padding and shadow blur/offset scale with the font asset's `atlasPadding` and clamp at one
  padding (`atlasPadding + 1` texels).
- Container and element clipping controls: `overflow: visible` (text and blurred shadow extend past
  the element box), `overflow: hidden` (clips at the element box), and a rounded parent with
  `overflow: hidden; border-radius: 14px` (`clip-round-parent`).
- `opacity: 0.5` and translucent `color` alpha (`opacity-and-alpha`), multi-line tight
  ascender/descender glyphs (`multiline-glyphs`), rich-text per-glyph `<color>` tags with shadow
  (`richtext-color`), retained TextCore settings when offset and blur return to zero while attached
  to a panel (`dyn-remove`), and detach/re-attach resetting those settings alongside
  `UsageHints.DynamicColor` (`detach-and-dyncolor`).

What it shows (Unity 6000.0.71f1):
- UI Toolkit pads glyph quads up to `atlasPadding + 1` atlas texels and clamps SDF underlay
  softness and offset to one atlas padding; blur past one padding stops at the padded glyph quad
  bound as in Unity.
- Once a text element allocates TextCore settings while attached to a panel, it retains that slot
  until detached (so setting offset and blur back to 0 still draws `underlayColor` under a
  translucent face; detaching and re-attaching resets it).
- Single-colour SDF draws with active TextCore settings or `UsageHints.DynamicColor` read their
  unquantized face colour from shader info (`flags.w = 2`), while rich-text draws with multiple
  colours keep per-vertex colours (`flags.w = 0`).

Other release families are unmeasured (`Compat.UitkTextCoreSettingsMeasured`).

```sh
cache="${XDG_CACHE_HOME:-$HOME/.cache}/unbound/validation/runs/uitktextshadowclip"
python3 tests/projects/uitktextshadowclip/run.py native --release 6000.0.71f1 --output "$cache/native-a"
python3 tests/projects/uitktextshadowclip/run.py native --release 6000.0.71f1 --output "$cache/native-b"
python3 tests/projects/uitktextshadowclip/run.py publish --release 6000.0.71f1 --captures "$cache/native-a" "$cache/native-b"
python3 tests/projects/uitktextshadowclip/run.py engine --release 6000.0.71f1 --output "$cache/engine" \
  --cli /path/to/unbound --managed /path/to/managed
python3 tests/projects/uitktextshadowclip/verify.py --release 6000.0.71f1 --candidate "$cache/engine/capture"
```

## Reference

`Reference/unity-6000.0.71f1`: two byte-identical Linux Editor captures (OpenGL on an NVIDIA GPU).
