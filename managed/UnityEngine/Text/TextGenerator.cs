using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    [Flags]
    internal enum TextGenerationError
    {
        None = 0,
        CustomSizeOnNonDynamicFont = 1,
        CustomStyleOnNonDynamicFont = 2,
        NoFont = 4,
    }

    /// <summary>What a <see cref="TextGenerator"/> lays text out with.</summary>
    public partial struct TextGenerationSettings
    {
        public Font font;
        public Color color;
        public int fontSize;
        public float lineSpacing;
        public bool richText;
        public float scaleFactor;
        public FontStyle fontStyle;
        public TextAnchor textAnchor;
        public bool alignByGeometry;
        public bool resizeTextForBestFit;
        public int resizeTextMinSize;
        public int resizeTextMaxSize;
        public bool updateBounds;
        public VerticalWrapMode verticalOverflow;
        public HorizontalWrapMode horizontalOverflow;
        public Vector2 generationExtents;
        public Vector2 pivot;
        public bool generateOutOfBounds;

        bool CompareColors(Color left, Color right) =>
            Mathf.Approximately(left.r, right.r) && Mathf.Approximately(left.g, right.g) &&
            Mathf.Approximately(left.b, right.b) && Mathf.Approximately(left.a, right.a);

        bool CompareVector2(Vector2 left, Vector2 right) =>
            Mathf.Approximately(left.x, right.x) && Mathf.Approximately(left.y, right.y);

        public bool Equals(TextGenerationSettings other) =>
            CompareColors(color, other.color) && fontSize == other.fontSize && Mathf.Approximately(scaleFactor, other.scaleFactor) &&
            resizeTextMinSize == other.resizeTextMinSize && resizeTextMaxSize == other.resizeTextMaxSize &&
            Mathf.Approximately(lineSpacing, other.lineSpacing) && fontStyle == other.fontStyle && richText == other.richText &&
            textAnchor == other.textAnchor && alignByGeometry == other.alignByGeometry &&
            resizeTextForBestFit == other.resizeTextForBestFit && updateBounds == other.updateBounds &&
            horizontalOverflow == other.horizontalOverflow && verticalOverflow == other.verticalOverflow &&
            CompareVector2(generationExtents, other.generationExtents) && CompareVector2(pivot, other.pivot) && font == other.font;
    }

    /// <summary>A character of generated text: where the cursor before it is, and its advance.</summary>
    public partial struct UICharInfo
    {
        public Vector2 cursorPos;
        public float charWidth;
    }

    /// <summary>A line of generated text.</summary>
    public partial struct UILineInfo
    {
        public int startCharIdx;
        public int height;
        public float topY;
        public float leading;
    }

    /// <summary>
    /// Lays text out with a font as Unity's legacy text generator does (UI Text, TextMesh): rich text,
    /// wrapping, alignment, best fit; it gives 4 vertices per visible character (top left, top right,
    /// bottom right, bottom left), one <see cref="UICharInfo"/> per character plus the end, and the lines.
    /// Positions are in pixels (settings' units times <c>scaleFactor</c>) relative to the pivot.
    /// </summary>
    public sealed partial class TextGenerator : IDisposable
    {
        internal IntPtr m_Ptr;
        string m_LastString;
        TextGenerationSettings m_LastSettings;
        bool m_HasGenerated;
        TextGenerationError m_LastValid;
        int m_Generation;
        readonly List<UIVertex> m_Verts;
        readonly List<UICharInfo> m_Characters;
        readonly List<UILineInfo> m_Lines;
        Rect m_RectExtents;
        int m_FontSizeUsedForBestFit;

        static int s_Generation;

        public TextGenerator() : this(50) { }

        public TextGenerator(int initialCapacity)
        {
            m_Verts = new List<UIVertex>((initialCapacity + 1) * 4);
            m_Characters = new List<UICharInfo>(initialCapacity + 1);
            m_Lines = new List<UILineInfo>(20);
        }

        void IDisposable.Dispose() { }

        /// <summary>Invalidates every generator (fonts changed).</summary>
        internal static void InvalidateAll() => s_Generation++;

        public void Invalidate() => m_HasGenerated = false;

        public int characterCountVisible => characterCount - 1;

        public IList<UIVertex> verts => m_Verts;

        public IList<UICharInfo> characters => m_Characters;

        public IList<UILineInfo> lines => m_Lines;

        public Rect rectExtents => m_RectExtents;

        public int vertexCount => m_Verts.Count;

        public int characterCount => m_Characters.Count;

        public int lineCount => m_Lines.Count;

        public int fontSizeUsedForBestFit => m_FontSizeUsedForBestFit;

        public void GetCharacters(List<UICharInfo> characters)
        {
            characters.Clear();
            characters.AddRange(m_Characters);
        }

        public void GetLines(List<UILineInfo> lines)
        {
            lines.Clear();
            lines.AddRange(m_Lines);
        }

        public void GetVertices(List<UIVertex> vertices)
        {
            vertices.Clear();
            vertices.AddRange(m_Verts);
        }

        public UIVertex[] GetVerticesArray() => m_Verts.ToArray();

        public UICharInfo[] GetCharactersArray() => m_Characters.ToArray();

        public UILineInfo[] GetLinesArray() => m_Lines.ToArray();

        public float GetPreferredWidth(string str, TextGenerationSettings settings)
        {
            settings.horizontalOverflow = HorizontalWrapMode.Overflow;
            settings.verticalOverflow = VerticalWrapMode.Overflow;
            settings.updateBounds = true;
            Populate(str, settings);
            return rectExtents.width;
        }

        public float GetPreferredHeight(string str, TextGenerationSettings settings)
        {
            settings.verticalOverflow = VerticalWrapMode.Overflow;
            settings.updateBounds = true;
            Populate(str, settings);
            return rectExtents.height;
        }

        public bool PopulateWithErrors(string str, TextGenerationSettings settings, GameObject context)
        {
            var error = PopulateWithError(str, settings);
            if (error == TextGenerationError.None) return true;
            if ((error & TextGenerationError.CustomSizeOnNonDynamicFont) != 0)
                Debug.LogErrorFormat(context, "Font '{0}' is not dynamic, which is required to override its size", settings.font);
            if ((error & TextGenerationError.CustomStyleOnNonDynamicFont) != 0)
                Debug.LogErrorFormat(context, "Font '{0}' is not dynamic, which is required to override its style", settings.font);
            return false;
        }

        public bool Populate(string str, TextGenerationSettings settings) => PopulateWithError(str, settings) == TextGenerationError.None;

        TextGenerationError PopulateWithError(string str, TextGenerationSettings settings)
        {
            if (m_HasGenerated && m_Generation == s_Generation && str == m_LastString && settings.Equals(m_LastSettings))
                return m_LastValid;
            m_LastValid = PopulateAlways(str, settings);
            return m_LastValid;
        }

        TextGenerationError PopulateAlways(string str, TextGenerationSettings settings)
        {
            m_LastString = str;
            m_HasGenerated = true;
            m_Generation = s_Generation;
            m_LastSettings = settings;
            var valid = ValidatedSettings(settings);
            Populate_Internal(str, valid.font, valid.color, valid.fontSize, valid.scaleFactor, valid.lineSpacing, valid.fontStyle,
                valid.richText, valid.resizeTextForBestFit, valid.resizeTextMinSize, valid.resizeTextMaxSize, valid.verticalOverflow,
                valid.horizontalOverflow, valid.updateBounds, valid.textAnchor, valid.generationExtents, valid.pivot,
                valid.generateOutOfBounds, valid.alignByGeometry, out var error);
            m_LastValid = error;
            return error;
        }

        TextGenerationSettings ValidatedSettings(TextGenerationSettings settings)
        {
            if (settings.font != null && settings.font.dynamic) return settings;
            if (settings.fontSize != 0 || settings.fontStyle != FontStyle.Normal)
            {
                if (settings.font != null)
                    Debug.LogWarningFormat(settings.font, "Font size and style overrides are only supported for dynamic fonts. Font '{0}' is not dynamic.", settings.font.name);
                settings.fontSize = 0;
                settings.fontStyle = FontStyle.Normal;
            }
            if (settings.resizeTextForBestFit)
            {
                if (settings.font != null)
                    Debug.LogWarningFormat(settings.font, "BestFit is only supported for dynamic fonts. Font '{0}' is not dynamic.", settings.font.name);
                settings.resizeTextForBestFit = false;
            }
            return settings;
        }

        internal bool Populate_Internal(string str, Font font, Color color, int fontSize, float scaleFactor, float lineSpacing, FontStyle style,
            bool richText, bool resizeTextForBestFit, int resizeTextMinSize, int resizeTextMaxSize, int verticalOverFlow, int horizontalOverflow,
            bool updateBounds, TextAnchor anchor, float extentsX, float extentsY, float pivotX, float pivotY, bool generateOutOfBounds,
            bool alignByGeometry, out uint error)
        {
            bool result = Populate_Internal(str, font, color, fontSize, scaleFactor, lineSpacing, style, richText, resizeTextForBestFit,
                resizeTextMinSize, resizeTextMaxSize, (VerticalWrapMode)verticalOverFlow, (HorizontalWrapMode)horizontalOverflow, updateBounds,
                anchor, new Vector2(extentsX, extentsY), new Vector2(pivotX, pivotY), generateOutOfBounds, alignByGeometry, out var e);
            error = (uint)e;
            return result;
        }

        internal bool Populate_Internal(string str, Font font, Color color, int fontSize, float scaleFactor, float lineSpacing, FontStyle style,
            bool richText, bool resizeTextForBestFit, int resizeTextMinSize, int resizeTextMaxSize, VerticalWrapMode verticalOverFlow,
            HorizontalWrapMode horizontalOverflow, bool updateBounds, TextAnchor anchor, Vector2 extents, Vector2 pivot, bool generateOutOfBounds,
            bool alignByGeometry, out TextGenerationError error)
        {
            m_Verts.Clear();
            m_Characters.Clear();
            m_Lines.Clear();
            m_RectExtents = default;
            m_FontSizeUsedForBestFit = 0;
            if (font == null)
            {
                error = TextGenerationError.NoFont;
                return false;
            }
            error = TextGenerationError.None;
            var request = new TextLayout.Request
            {
                Text = str ?? "",
                Font = font,
                Color = color,
                FontSize = fontSize,
                ScaleFactor = scaleFactor,
                LineSpacing = lineSpacing,
                Style = style,
                RichText = richText,
                BestFit = resizeTextForBestFit,
                MinSize = resizeTextMinSize,
                MaxSize = resizeTextMaxSize,
                VerticalOverflow = verticalOverFlow,
                HorizontalOverflow = horizontalOverflow,
                UpdateBounds = updateBounds,
                Anchor = anchor,
                Extents = extents,
                Pivot = pivot,
                AlignByGeometry = alignByGeometry,
            };
            TextLayout.Generate(request, m_Verts, m_Characters, m_Lines, out m_RectExtents, out m_FontSizeUsedForBestFit);
            return true;
        }
    }
}

namespace Unbound.Runtime
{
    using UnityEngine;

    /// <summary>The legacy text layout behind <see cref="TextGenerator"/>.</summary>
    internal static class TextLayout
    {
        internal struct Request
        {
            internal string Text;
            internal Font Font;
            internal Color Color;
            internal int FontSize;
            internal float ScaleFactor;
            internal float LineSpacing;
            internal FontStyle Style;
            internal bool RichText;
            internal bool BestFit;
            internal int MinSize;
            internal int MaxSize;
            internal VerticalWrapMode VerticalOverflow;
            internal HorizontalWrapMode HorizontalOverflow;
            internal bool UpdateBounds;
            internal TextAnchor Anchor;
            internal Vector2 Extents;
            internal Vector2 Pivot;
            internal bool AlignByGeometry;
        }

        internal enum Kind : byte
        {
            /// <summary>A character drawn with a glyph (whitespace too: it advances without vertices).</summary>
            Glyph,
            /// <summary>Part of a rich text tag, or the second half of a surrogate pair: nothing.</summary>
            Hidden,
            Newline,
            Quad,
        }

        /// <summary>One UTF-16 unit of the text.</summary>
        internal struct Item
        {
            internal Kind Kind;
            internal int Codepoint;
            /// <summary>The size a size tag sets (in settings units), 0 for the base size.</summary>
            internal float TagSize;
            internal FontStyle Style;
            internal Color32 Color;
            internal float QuadSize;
            internal Rect QuadUV;
            // Measured at a base size:
            internal int PixelSize;
            internal float Advance;
            internal bool Visible;
            internal float MinX, MaxX, MinY, MaxY;
            internal AtlasGlyph Glyph;
            internal int CustomIndex;
        }

        internal struct Line
        {
            internal int Start;
            /// <summary>One past the last item (a newline belongs to its line).</summary>
            internal int End;
            internal float Width;
            /// <summary>Width excluding trailing whitespace (for wrap and BestFit horizontal fit checks).</summary>
            internal float ContentWidth;
            internal float GeometryMin;
            internal float GeometryMax;
            /// <summary>Highest and lowest quad vertex Y relative to the baseline (Y-up, including atlas padding).</summary>
            internal float GeometryTop;
            internal float GeometryBottom;
            internal bool HasGeometry;
            internal int Size;
            /// <summary>The font's line spacing at the size, unrounded (`UILineInfo.height` truncates it).</summary>
            internal float Height;
            /// <summary>Ascent and descent rounded to pixels: the baseline is `Ascent` below the
            /// line's top, and the last line of a block takes `Ascent + Descent`.</summary>
            internal int Ascent;
            internal int Descent;

            /// <summary>The line spacing rounded to pixels, before the settings' line spacing.</summary>
            internal int Advance => (int)Round(Height);

            internal int Body => Ascent + Descent;

            internal int Leading => Advance - Body;

            /// <summary>Baseline-to-baseline distance from <paramref name="previous"/> to this line.</summary>
            internal int BaselineStepFrom(in Line previous, float lineSpacing) =>
                (int)Round((Ascent + previous.Descent + Leading) * lineSpacing);
        }

        const float Epsilon = 0.001f;
        // The stored fitting bounds include this margin, measured by textcolor generator controls.
        const float BoundsPadding = 0.0001f;

        static float Round(float v) => (float)Math.Floor(v + 0.5f);

        internal static void Generate(Request r, List<UIVertex> verts, List<UICharInfo> chars, List<UILineInfo> lines, out Rect extents, out int bestFitSize)
        {
            var font = r.Font;
            float scale = r.ScaleFactor > 0f ? r.ScaleFactor : 1f;
            var ext = r.Extents * scale;
            // Layout scratch from pools that a nested generation (a font texture rebuilt in the
            // middle of one) takes its own from: a generation allocates nothing once warm.
            var buffer = Scratch.RentItems(r.Text.Length);
            var trial = Scratch.RentLines();
            var layout = Scratch.RentLines();
            try
            {
                GenerateCore(r, buffer.AsSpan(0, r.Text.Length), trial, layout, verts, chars, lines, font, scale, ext, out extents, out bestFitSize);
            }
            finally
            {
                Scratch.Return(buffer, r.Text.Length);
                Scratch.Return(trial);
                Scratch.Return(layout);
            }
        }

        static void GenerateCore(Request r, Span<Item> items, List<Line> trial, List<Line> layout, List<UIVertex> verts, List<UICharInfo> chars,
            List<UILineInfo> lines, Font font, float scale, Vector2 ext, out Rect extents, out int bestFitSize)
        {
            RichText.Parse(r.Text, r.RichText, r.Style, (Color32)r.Color, items);

            int baseSize = font.dynamic && r.FontSize > 0 ? r.FontSize : font.fontSize;
            int pixelSize = PixelSizeOf(font, baseSize, scale);
            bestFitSize = 0;
            // Best fit: the largest size that fits, words whole; along an axis that overflows
            // everything fits, and text that overflows both ways keeps its size (measured:
            // preferred heights of best-fit text are its maximum size's, preferred widths its own).
            if (r.BestFit && font.dynamic && !(r.HorizontalOverflow == HorizontalWrapMode.Overflow && r.VerticalOverflow == VerticalWrapMode.Overflow))
            {
                int lo = Math.Max(1, PixelSizeOf(font, r.MinSize, scale)), hi = Math.Max(lo, PixelSizeOf(font, r.MaxSize, scale));
                int best = lo;
                while (lo <= hi)
                {
                    int mid = (lo + hi) / 2;
                    Measure(items, font, mid, scale);
                    BreakLines(items, font, r, ext.x, mid, trial);
                    if (Fits(trial, r, ext))
                    {
                        best = mid;
                        lo = mid + 1;
                    }
                    else
                    {
                        hi = mid - 1;
                    }
                }
                pixelSize = best;
            }
            bestFitSize = pixelSize;
            Measure(items, font, pixelSize, scale);
            // Put the glyphs in the font texture; this may rebuild it (and raise textureRebuilt).
            if (Compat.LegacyGeneratorBoundsMeasured && font.m_Source != null)
            {
                // The base space is cached before the text, including text without whitespace.
                var space = Scratch.RentKeys();
                try
                {
                    space.Add(new GlyphKey(' ', pixelSize, r.Style));
                    font.Atlas.Request(space);
                }
                finally { Scratch.Return(space); }
            }
            RequestGlyphs(items, font);
            BreakLines(items, font, r, ext.x, pixelSize, layout);

            float fitPad = Compat.LegacyGeneratorBoundsMeasured ? BoundsPadding : Epsilon;
            int kept = layout.Count;
            if (r.VerticalOverflow == VerticalWrapMode.Truncate)
            {
                int baselineDown = 0;
                for (int i = 0; i < layout.Count; i++)
                {
                    var line = layout[i];
                    int nextBaseline = i == 0 ? line.Ascent : baselineDown + line.BaselineStepFrom(layout[i - 1], r.LineSpacing);
                    if (nextBaseline + line.Descent > ext.y + fitPad)
                    {
                        kept = i;
                        break;
                    }
                    baselineDown = nextBaseline;
                }
            }

            int blockHeight = 0;
            float maxWidth = 0f;
            float blockGeomMinDown = float.PositiveInfinity;
            float blockGeomMaxDown = float.NegativeInfinity;
            bool blockHasGeometry = false;
            int curBaselineDown = 0;
            for (int i = 0; i < kept; i++)
            {
                var line = layout[i];
                curBaselineDown = i == 0 ? line.Ascent : curBaselineDown + line.BaselineStepFrom(layout[i - 1], r.LineSpacing);
                blockHeight = curBaselineDown + line.Descent;
                maxWidth = Math.Max(maxWidth, line.Width);
                if (r.AlignByGeometry && line.HasGeometry)
                {
                    float topDown = curBaselineDown - line.GeometryTop;
                    float bottomDown = curBaselineDown - line.GeometryBottom;
                    if (!blockHasGeometry)
                    {
                        blockGeomMinDown = topDown;
                        blockGeomMaxDown = bottomDown;
                        blockHasGeometry = true;
                    }
                    else
                    {
                        if (topDown < blockGeomMinDown) blockGeomMinDown = topDown;
                        if (bottomDown > blockGeomMaxDown) blockGeomMaxDown = bottomDown;
                    }
                }
            }

            float align = Horizontal(r.Anchor);
            float vertical = Vertical(r.Anchor);
            bool useMeasuredBounds = Compat.LegacyGeneratorBoundsMeasured;
            float boundsPadding = useMeasuredBounds ? BoundsPadding : 0f;
            float contentTopDown = r.AlignByGeometry && blockHasGeometry ? blockGeomMinDown : 0f;
            float contentHeight = r.AlignByGeometry && blockHasGeometry ? blockGeomMaxDown - blockGeomMinDown : blockHeight;
            float boundsWidth = useMeasuredBounds && r.UpdateBounds && r.HorizontalOverflow == HorizontalWrapMode.Overflow
                ? maxWidth : ext.x + boundsPadding;
            float boundsHeight = r.UpdateBounds && r.VerticalOverflow == VerticalWrapMode.Overflow
                ? contentHeight : ext.y + boundsPadding;
            float top0;
            if (useMeasuredBounds)
            {
                // The fitting rectangle keeps its margin unless updated overflow bounds replace
                // that axis. Apply the pivot, alignment and geometry top offset together before rounding.
                top0 = -Round(vertical * (boundsHeight - contentHeight) - (1f - r.Pivot.y) * boundsHeight - contentTopDown);
            }
            else
            {
                float yMaxRaw = (1f - r.Pivot.y) * ext.y;
                float yMax = Ceil(yMaxRaw), yMin = Floor(yMaxRaw - ext.y);
                top0 = Floor(yMax - (yMax - yMin - contentHeight) * vertical) + Round(contentTopDown);
            }

            float globalOffsetX = Round((align - r.Pivot.x) * boundsWidth);
            float lastTop = top0, lastX = globalOffsetX;
            int lineBaselineDown = 0;
            for (int li = 0; li < kept; li++)
            {
                var line = layout[li];
                lineBaselineDown = li == 0 ? line.Ascent : lineBaselineDown + line.BaselineStepFrom(layout[li - 1], r.LineSpacing);
                float top = top0 - (lineBaselineDown - line.Ascent);
                float baseline = top0 - lineBaselineDown;
                float lineAnchorX;
                if (r.AlignByGeometry && line.HasGeometry)
                    lineAnchorX = align == 0f ? line.GeometryMin : (align == 1f ? line.GeometryMax : (line.GeometryMin + line.GeometryMax) * 0.5f);
                else
                    lineAnchorX = line.Width * align;
                float x0 = -Round(lineAnchorX) + globalOffsetX;
                lines.Add(new UILineInfo
                {
                    startCharIdx = line.Start,
                    height = (int)line.Height,
                    topY = top,
                    leading = line.Leading,
                });
                float pen = 0f;
                for (int i = line.Start; i < line.End; i++)
                {
                    var item = items[i];
                    chars.Add(new UICharInfo { cursorPos = new Vector2(x0 + pen, top), charWidth = item.Advance });
                    if (item.Visible) EmitQuad(verts, item, font, x0 + pen, baseline);
                    pen += item.Advance;
                }
                lastTop = top;
                lastX = x0 + pen;
            }
            chars.Add(new UICharInfo { cursorPos = new Vector2(lastX, lastTop), charWidth = 0f });

            // Measured: the bounds start at the origin; along an axis the text overflows they are
            // the text's size, otherwise the generation extents.
            extents = r.UpdateBounds
                ? new Rect(0f, 0f, r.HorizontalOverflow == HorizontalWrapMode.Overflow ? maxWidth : ext.x + boundsPadding,
                    r.VerticalOverflow == VerticalWrapMode.Overflow ? contentHeight : ext.y + boundsPadding)
                : new Rect(0f, 0f, ext.x + boundsPadding, ext.y + boundsPadding);
        }

        /// <summary>
        /// The layout of a legacy <see cref="TextMesh"/>, which differs from UI Text's in its metrics
        /// and placement (matches the Unity 6000.0.71f1 Editor, tests/projects/textmesh). Positions
        /// are in font pixels, y up, about the point the anchor names:
        /// - a line's baseline is its unrounded ascent below its top; lines step down by the font's
        ///   unrounded line spacing at the line's largest size times <paramref name="lineSpacing"/>;
        ///   the block is those steps plus the last line's ascent minus descent high, and as wide as
        ///   its widest line (trailing spaces count); lines are aligned within it, unrounded;
        /// - a tab moves the pen to the next multiple, strictly after it, of the whole part of
        ///   <paramref name="tabSize"/> times the space's advance (a width of 0 or less goes to the
        ///   line's start);
        /// - every character except whitespace and newlines has a quad: a glyph the font lacks gets an
        ///   empty one (a dynamic font's padded empty glyph in its texture, a custom font's a point at
        ///   the pen), as does a carriage return, and they do not advance.
        /// <paramref name="verts"/> receives four vertices per quad (top left, top right, bottom
        /// right, bottom left); <paramref name="rect"/> is the block.
        /// </summary>
        [ThreadStatic] static List<(int Start, int End, int Size, float Width)> s_MeshLines;

        internal static void GenerateTextMesh(string text, Font font, Color color, int fontSize, FontStyle style, float lineSpacing,
            bool richText, TextAnchor anchor, TextAlignment alignment, float tabSize, List<UIVertex> verts, out Rect rect)
        {
            verts.Clear();
            text ??= "";
            var buffer = Scratch.RentItems(text.Length);
            try
            {
                GenerateTextMeshCore(text, buffer.AsSpan(0, text.Length), font, color, fontSize, style, lineSpacing, richText, anchor, alignment, tabSize, verts, out rect);
            }
            finally { Scratch.Return(buffer, text.Length); }
        }

        static void GenerateTextMeshCore(string text, Span<Item> items, Font font, Color color, int fontSize, FontStyle style, float lineSpacing,
            bool richText, TextAnchor anchor, TextAlignment alignment, float tabSize, List<UIVertex> verts, out Rect rect)
        {
            RichText.Parse(text, richText, style, (Color32)color, items);
            int basePixelSize = font.PixelSize(font.dynamic ? fontSize : 0);
            Measure(items, font, basePixelSize, 1f);
            for (int i = 0; i < items.Length; i++)
            {
                ref var item = ref items[i];
                if (item.Kind != Kind.Glyph || item.Visible || IsSpace(item.Codepoint)) continue;
                // A character the font has no pixels for still gets its (empty) quad; one the font
                // lacks does not advance (measured), one it has keeps its advance.
                item.Visible = true;
                if (item.CustomIndex < 0 && (item.Glyph == null || !item.Glyph.Found)) item.Advance = 0f;
            }
            RequestGlyphs(items, font);

            // Lines: their sizes, metrics and widths (tabs resolved).
            int wholeTab = (int)tabSize;
            var lines = s_MeshLines ??= new List<(int Start, int End, int Size, float Width)>();
            lines.Clear();
            int start = 0;
            for (int i = 0; i <= items.Length; i++)
            {
                if (i < items.Length && items[i].Kind != Kind.Newline) continue;
                int end = i < items.Length ? i + 1 : i;
                int size = 0;
                float pen = 0f;
                for (int k = start; k < end; k++)
                {
                    ref var item = ref items[k];
                    if (item.Kind != Kind.Glyph && item.Kind != Kind.Quad) continue;
                    size = Math.Max(size, item.PixelSize);
                    if (item.Kind == Kind.Glyph && item.Codepoint == '\t')
                    {
                        float stop = wholeTab * SpaceAdvance(font, item);
                        item.Advance = stop > 0f ? ((float)Math.Floor(pen / stop) + 1f) * stop - pen : -pen;
                    }
                    pen += item.Advance;
                }
                if (size == 0)
                {
                    int at = Math.Min(start, items.Length - 1);
                    size = at >= 0 && items[at].PixelSize > 0 ? items[at].PixelSize : basePixelSize;
                }
                lines.Add((start, end, size, pen));
                start = end;
                if (i == items.Length) break;
            }

            float width = 0f, height = 0f;
            for (int li = 0; li < lines.Count; li++)
            {
                width = Math.Max(width, lines[li].Width);
                int size = lines[li].Size;
                height += li < lines.Count - 1 ? font.LineSpacingAt(size) * lineSpacing : font.AscentAt(size) - font.DescentAt(size);
            }
            float left = -width * AnchorColumn(anchor) * 0.5f;
            float top = height * AnchorRow(anchor) * 0.5f;
            float align = alignment == TextAlignment.Center ? 0.5f : alignment == TextAlignment.Right ? 1f : 0f;
            float lineTop = top;
            foreach (var line in lines)
            {
                float baseline = lineTop - font.AscentAt(line.Size);
                float pen = left + (width - line.Width) * align;
                for (int i = line.Start; i < line.End; i++)
                {
                    var item = items[i];
                    if (item.Visible)
                    {
                        if (item.Kind == Kind.Quad || item.Glyph != null || item.CustomIndex >= 0) EmitQuad(verts, item, font, pen, baseline);
                        else EmitPoint(verts, item.Color, pen, baseline);
                    }
                    // A carriage return is an empty quad at the pen.
                    else if (item.Kind == Kind.Hidden && text[i] == '\r') EmitPoint(verts, item.Color, pen, baseline);
                    pen += item.Kind == Kind.Glyph || item.Kind == Kind.Quad ? item.Advance : 0f;
                }
                lineTop -= font.LineSpacingAt(line.Size) * lineSpacing;
            }
            rect = new Rect(left, top - height, width, height);
        }

        static float SpaceAdvance(Font font, in Item item)
        {
            if (font.m_Source != null)
                return font.Atlas.Get(new GlyphKey(' ', item.PixelSize, font.dynamic ? item.Style : FontStyle.Normal)).Advance;
#pragma warning disable 618
            foreach (var info in font.m_CharacterRects)
                if (info.index == ' ') return info.width;
#pragma warning restore 618
            return 0f;
        }

        static void EmitPoint(List<UIVertex> verts, Color32 color, float x, float y)
        {
            var v = UIVertex.simpleVert;
            v.color = color;
            v.position = new Vector3(x, y, 0f);
            v.uv0 = Vector4.zero;
            for (int k = 0; k < 4; k++) verts.Add(v);
        }

        static int AnchorRow(TextAnchor a) => a >= TextAnchor.UpperLeft && a <= TextAnchor.LowerRight ? (int)a / 3 : 0;

        static int AnchorColumn(TextAnchor a) => a >= TextAnchor.UpperLeft && a <= TextAnchor.LowerRight ? (int)a % 3 : 0;

        static float Floor(float v) => (float)Math.Floor(v + Epsilon);

        static float Ceil(float v) => (float)Math.Ceiling(v - Epsilon);

        /// <summary>A size in pixels: the scaled size truncated (measured: 32 at 0.703125 is 22).</summary>
        static int PixelSizeOf(Font font, int size, float scale) =>
            font.dynamic ? Math.Max(1, (int)(size * scale)) : font.PixelSize(0);

        static float Horizontal(TextAnchor a)
        {
            switch (a)
            {
                case TextAnchor.UpperCenter:
                case TextAnchor.MiddleCenter:
                case TextAnchor.LowerCenter:
                    return 0.5f;
                case TextAnchor.UpperRight:
                case TextAnchor.MiddleRight:
                case TextAnchor.LowerRight:
                    return 1f;
                default:
                    return 0f;
            }
        }

        static float Vertical(TextAnchor a)
        {
            switch (a)
            {
                case TextAnchor.MiddleLeft:
                case TextAnchor.MiddleCenter:
                case TextAnchor.MiddleRight:
                    return 0.5f;
                case TextAnchor.LowerLeft:
                case TextAnchor.LowerCenter:
                case TextAnchor.LowerRight:
                    return 1f;
                default:
                    return 0f;
            }
        }

        static bool Fits(List<Line> lines, Request r, Vector2 ext)
        {
            if (s_BrokeWord) return false;
            float pad = Compat.LegacyGeneratorBoundsMeasured ? BoundsPadding : Epsilon;
            int baselineDown = 0;
            int height = 0;
            for (int i = 0; i < lines.Count; i++)
            {
                var line = lines[i];
                if (r.HorizontalOverflow == HorizontalWrapMode.Wrap && line.ContentWidth > ext.x + pad)
                    return false;
                baselineDown = i == 0 ? line.Ascent : baselineDown + line.BaselineStepFrom(lines[i - 1], r.LineSpacing);
                height = baselineDown + line.Descent;
            }
            return r.VerticalOverflow == VerticalWrapMode.Overflow || height <= ext.y + pad;
        }

        static bool IsSpace(int c) => c < 0x10000 && char.IsWhiteSpace((char)c);

        /// <summary>Advances and glyph boxes of the items at a base pixel size.</summary>
        static void Measure(Span<Item> items, Font font, int basePixelSize, float scale)
        {
            float spaceAdvance = -1f;
            for (int i = 0; i < items.Length; i++)
            {
                ref var item = ref items[i];
                item.Visible = false;
                item.Advance = 0f;
                item.Glyph = null;
                item.CustomIndex = -1;
                item.PixelSize = item.TagSize > 0f && font.dynamic ? Math.Max(1, (int)(item.TagSize * scale)) : basePixelSize;
                if (item.Kind == Kind.Quad)
                {
                    float size = item.QuadSize > 0f ? item.QuadSize * scale : item.PixelSize;
                    item.Advance = size;
                    item.Visible = size > 0f;
                    item.MinX = 0f;
                    item.MaxX = size;
                    item.MinY = 0f;
                    item.MaxY = size;
                    continue;
                }
                if (item.Kind != Kind.Glyph) continue;
                var style = font.dynamic ? item.Style : FontStyle.Normal;
                if (font.m_Source != null)
                {
                    var glyph = font.Atlas.Get(new GlyphKey(item.Codepoint, item.PixelSize, style));
                    item.Glyph = glyph;
                    item.Advance = glyph.Found ? glyph.Advance : 0f;
                    if (item.Codepoint == '\t' && (!glyph.Found || glyph.Advance <= 0f))
                    {
                        if (spaceAdvance < 0f) spaceAdvance = font.Atlas.Get(new GlyphKey(' ', item.PixelSize, style)).Advance;
                        item.Advance = spaceAdvance * 4f;
                    }
                    item.Visible = glyph.Found && glyph.HasPixels && !IsSpace(item.Codepoint);
                    item.MinX = glyph.Left;
                    item.MaxX = glyph.Left + glyph.Width;
                    item.MaxY = glyph.Top;
                    item.MinY = glyph.Top - glyph.Height;
                }
                else
                {
                    var rects = font.m_CharacterRects;
                    for (int k = 0; k < rects.Count; k++)
                    {
                        if (rects[k].index != item.Codepoint) continue;
                        var info = rects[k];
#pragma warning disable 618
                        item.CustomIndex = k;
                        item.Advance = info.width;
                        item.MinX = info.vert.x;
                        item.MaxX = info.vert.x + info.vert.width;
                        item.MaxY = info.vert.y;
                        item.MinY = info.vert.y + info.vert.height;
#pragma warning restore 618
                        item.Visible = !IsSpace(item.Codepoint) && item.MaxX > item.MinX;
                        break;
                    }
                }
                if (font.m_Tracking != 1f && font.m_Source == null) item.Advance *= font.m_Tracking;
            }
        }

        static void RequestGlyphs(Span<Item> items, Font font)
        {
            if (font.m_Source == null) return;
            var keys = Scratch.RentKeys();
            try
            {
                // Every character of the text takes a cell, with or without pixels (a space, one
                // the font lacks), as Unity caches a text's characters.
                foreach (var item in items)
                    if (item.Kind == Kind.Glyph && item.Glyph != null) keys.Add(item.Glyph.Key);
                if (keys.Count > 0) font.Atlas.Request(keys);
            }
            finally { Scratch.Return(keys); }
        }

        /// <summary>Breaks the items into lines: at newlines and, when wrapping, after the last space
        /// that keeps the line within the width (a word longer than the width breaks between characters).</summary>
        /// <summary>Whether the last <see cref="BreakLines"/> had to break a word between characters.</summary>
        [ThreadStatic] static bool s_BrokeWord;

        static void BreakLines(Span<Item> items, Font font, Request r, float width, int basePixelSize, List<Line> lines)
        {
            s_BrokeWord = false;
            lines.Clear();
            bool wrap = r.HorizontalOverflow == HorizontalWrapMode.Wrap;
            float wrapPad = Compat.LegacyGeneratorBoundsMeasured ? BoundsPadding : Epsilon;
            int start = 0;
            float pen = 0f;
            int lastSpace = -1;
            bool hasContent = false;
            int i = 0;
            while (i < items.Length)
            {
                var item = items[i];
                if (item.Kind == Kind.Newline)
                {
                    lines.Add(MakeLine(items, font, start, i + 1, false, basePixelSize));
                    start = i + 1;
                    pen = 0f;
                    lastSpace = -1;
                    hasContent = false;
                    i++;
                    continue;
                }
                if (item.Kind == Kind.Hidden)
                {
                    i++;
                    continue;
                }
                bool space = item.Kind == Kind.Glyph && IsSpace(item.Codepoint);
                if (wrap && !space && hasContent && pen + item.Advance > width + wrapPad)
                {
                    int next = lastSpace >= start ? lastSpace + 1 : i;
                    if (lastSpace < start) s_BrokeWord = true;
                    lines.Add(MakeLine(items, font, start, next, true, basePixelSize));
                    start = next;
                    pen = 0f;
                    lastSpace = -1;
                    hasContent = false;
                    i = next;
                    continue;
                }
                pen += item.Advance;
                if (space) lastSpace = i;
                else hasContent = true;
                i++;
            }
            lines.Add(MakeLine(items, font, start, items.Length, false, basePixelSize));
        }

        static Line MakeLine(Span<Item> items, Font font, int start, int end, bool wrapped, int basePixelSize)
        {
            var line = new Line { Start = start, End = end, Size = basePixelSize };
            int atlasPad = font.m_Source != null ? font.Atlas.Padding : 0;
            float pen = 0f, contentWidth = 0f;
            bool hasContentItem = false;
            for (int i = start; i < end; i++)
            {
                var item = items[i];
                if (item.Kind == Kind.Glyph || item.Kind == Kind.Quad)
                {
                    hasContentItem = true;
                    line.Size = Math.Max(line.Size, item.PixelSize);
                    if (item.Visible)
                    {
                        int itemPad = item.Kind == Kind.Glyph && item.Glyph != null ? atlasPad : 0;
                        float minX = pen + item.MinX - itemPad, maxX = pen + item.MaxX + itemPad;
                        float minY = item.MinY - itemPad, maxY = item.MaxY + itemPad;
                        if (!line.HasGeometry)
                        {
                            line.GeometryMin = minX;
                            line.GeometryMax = maxX;
                            line.GeometryBottom = minY;
                            line.GeometryTop = maxY;
                            line.HasGeometry = true;
                        }
                        else
                        {
                            if (minX < line.GeometryMin) line.GeometryMin = minX;
                            if (maxX > line.GeometryMax) line.GeometryMax = maxX;
                            if (minY < line.GeometryBottom) line.GeometryBottom = minY;
                            if (maxY > line.GeometryTop) line.GeometryTop = maxY;
                        }
                    }
                    pen += item.Advance;
                    // Trailing spaces do not count toward wrapped width or horizontal BestFit overflow.
                    if (item.Kind == Kind.Quad || !IsSpace(item.Codepoint)) contentWidth = pen;
                }
            }
            if (!hasContentItem)
            {
                // An empty line inherits the active size tag in effect where it starts, floored at basePixelSize.
                int at = Math.Min(start, items.Length - 1);
                if (at >= 0 && items[at].PixelSize > 0)
                    line.Size = Math.Max(line.Size, items[at].PixelSize);
            }
            line.Width = wrapped ? contentWidth : pen;
            line.ContentWidth = contentWidth;
            line.Height = font.LineSpacingAt(line.Size);
            line.Ascent = (int)Round(font.AscentAt(line.Size));
            // Round the signed (negative) descent with Floor(v + 0.5) before negating to a positive depth,
            // so half-integer descents (e.g. -12.5 -> -12 -> depth 12) match Unity 6000.0.71f1.
            line.Descent = -(int)Round(font.DescentAt(line.Size));
            return line;
        }

        static void EmitQuad(List<UIVertex> verts, in Item item, Font font, float x, float baseline)
        {
            // A dynamic font's glyph quad takes its character padding on every side (measured).
            int pad = item.Kind == Kind.Glyph && item.Glyph != null ? font.Atlas.Padding : 0;
            float left = x + item.MinX - pad, right = x + item.MaxX + pad;
            float top = baseline + item.MaxY + pad, bottom = baseline + item.MinY - pad;
            Vector2 tl, tr, br, bl;
            if (item.Kind == Kind.Quad)
            {
                var uv = item.QuadUV;
                bl = new Vector2(uv.xMin, uv.yMin);
                br = new Vector2(uv.xMax, uv.yMin);
                tr = new Vector2(uv.xMax, uv.yMax);
                tl = new Vector2(uv.xMin, uv.yMax);
            }
            else if (item.Glyph != null)
            {
                // The corners CharacterInfo reports for the glyph's cell (flipped or not).
#pragma warning disable 618
                var info = new CharacterInfo { uv = item.Glyph.Placed ? font.Atlas.UV(item.Glyph) : default, flipped = item.Glyph.Flipped };
#pragma warning restore 618
                bl = info.uvBottomLeft;
                br = info.uvBottomRight;
                tr = info.uvTopRight;
                tl = info.uvTopLeft;
            }
            else
            {
                var info = font.m_CharacterRects[item.CustomIndex];
                bl = info.uvBottomLeft;
                br = info.uvBottomRight;
                tr = info.uvTopRight;
                tl = info.uvTopLeft;
            }
            var v = UIVertex.simpleVert;
            v.color = item.Color;
            v.position = new Vector3(left, top, 0f);
            v.uv0 = new Vector4(tl.x, tl.y, 0f, 0f);
            verts.Add(v);
            v.position = new Vector3(right, top, 0f);
            v.uv0 = new Vector4(tr.x, tr.y, 0f, 0f);
            verts.Add(v);
            v.position = new Vector3(right, bottom, 0f);
            v.uv0 = new Vector4(br.x, br.y, 0f, 0f);
            verts.Add(v);
            v.position = new Vector3(left, bottom, 0f);
            v.uv0 = new Vector4(bl.x, bl.y, 0f, 0f);
            verts.Add(v);
        }
    }

    /// <summary>The layout's scratch: rented for one generation and given back after it, so a
    /// generation nested in another (a font texture rebuilt meanwhile) takes its own.</summary>
    static class Scratch
    {
        const int MaxPooledItems = 16384;
        const int MaxPooledListCapacity = 16384;
        const int MaxPoolDepth = 8;

        [ThreadStatic] static Stack<TextLayout.Item[]> s_Items;
        [ThreadStatic] static Stack<List<TextLayout.Line>> s_Lines;
        [ThreadStatic] static Stack<List<GlyphKey>> s_Keys;

        /// <summary>A cleared buffer of at least <paramref name="length"/> items.</summary>
        internal static TextLayout.Item[] RentItems(int length)
        {
            var free = s_Items ??= new Stack<TextLayout.Item[]>();
            var buffer = free.Count > 0 ? free.Pop() : null;
            if (buffer == null || buffer.Length < length)
                buffer = new TextLayout.Item[Math.Max(length, (buffer?.Length ?? 0) * 2)];
            return buffer;
        }

        internal static void Return(TextLayout.Item[] buffer, int usedLength)
        {
            if (buffer == null) return;
            // Release AtlasGlyph references immediately and avoid pinning oversized buffers on the thread.
            int clearLen = Math.Min(usedLength, buffer.Length);
            if (clearLen > 0) Array.Clear(buffer, 0, clearLen);
            if (buffer.Length <= MaxPooledItems && s_Items != null && s_Items.Count < MaxPoolDepth)
                s_Items.Push(buffer);
        }

        internal static List<TextLayout.Line> RentLines() => Rent(ref s_Lines);
        internal static List<GlyphKey> RentKeys() => Rent(ref s_Keys);

        internal static void Return(List<TextLayout.Line> list)
        {
            if (list == null) return;
            list.Clear();
            if (list.Capacity <= MaxPooledListCapacity && s_Lines != null && s_Lines.Count < MaxPoolDepth)
                s_Lines.Push(list);
        }

        internal static void Return(List<GlyphKey> list)
        {
            if (list == null) return;
            list.Clear();
            if (list.Capacity <= MaxPooledListCapacity && s_Keys != null && s_Keys.Count < MaxPoolDepth)
                s_Keys.Push(list);
        }

        internal static void ClearCache()
        {
            s_Items?.Clear();
            s_Lines?.Clear();
            s_Keys?.Clear();
        }

        static List<T> Rent<T>(ref Stack<List<T>> free)
        {
            free ??= new Stack<List<T>>();
            return free.Count > 0 ? free.Pop() : new List<T>();
        }
    }

    /// <summary>
    /// The legacy rich text tags: &lt;b&gt;, &lt;i&gt;, &lt;size=N&gt;, &lt;color=name|#rrggbb[aa]&gt;,
    /// &lt;material=N&gt; and &lt;quad ...&gt;. A tag only acts when it is well formed and, except quad,
    /// closed in the right nesting; otherwise it is ordinary text.
    /// </summary>
    internal static class RichText
    {
        enum TagKind : byte
        {
            None,
            Bold,
            Italic,
            Size,
            Color,
            Material,
            Quad,
        }

        struct Tag
        {
            internal int Start;
            internal int End;
            internal int ValueStart;
            internal int ValueLength;
            internal TagKind Kind;
            internal bool Closing;
            internal bool Valid;
            internal float SizeValue;
            internal Color32 ColorValue;
        }

        const int MaxRetainedTagCapacity = 2048;

        // Parsing calls nothing that could parse again: one set of scratch per thread.
        [ThreadStatic] static List<Tag> s_Tags;
        [ThreadStatic] static List<int> s_Open;
        [ThreadStatic] static Stack<float> s_Sizes;
        [ThreadStatic] static Stack<Color32> s_ColorStack;

        internal static void ClearCache()
        {
            s_Tags = null;
            s_Open = null;
            s_Sizes = null;
            s_ColorStack = null;
        }

        /// <summary>The items of <paramref name="text"/> into <paramref name="items"/> (one per
        /// UTF-16 unit, cleared by the caller).</summary>
        internal static void Parse(string text, bool rich, FontStyle style, Color32 color, Span<TextLayout.Item> items)
        {
            // Fast path for plain text or rich text without any '<' delimiter: zero tag/stack work.
            if (!rich || text.IndexOf('<') < 0)
            {
                for (int i = 0; i < text.Length; i++)
                {
                    ref var item = ref items[i];
                    item.Style = style;
                    item.Color = color;
                    item.TagSize = 0f;
                    char c = text[i];
                    if (c == '\n')
                    {
                        item.Kind = TextLayout.Kind.Newline;
                    }
                    else if (char.IsHighSurrogate(c) && i + 1 < text.Length && char.IsLowSurrogate(text[i + 1]))
                    {
                        item.Kind = TextLayout.Kind.Glyph;
                        item.Codepoint = char.ConvertToUtf32(c, text[i + 1]);
                        items[i + 1] = item;
                        items[i + 1].Kind = TextLayout.Kind.Hidden;
                        i++;
                    }
                    else if (c == '\r' || char.IsSurrogate(c))
                    {
                        item.Kind = TextLayout.Kind.Hidden;
                    }
                    else
                    {
                        item.Kind = TextLayout.Kind.Glyph;
                        item.Codepoint = c;
                    }
                }
                return;
            }

            var tags = s_Tags ??= new List<Tag>();
            tags.Clear();
            FindTags(text, tags);
            int tagIndex = 0;
            int bold = 0, italic = 0;
            var sizes = s_Sizes ??= new Stack<float>();
            var colors = s_ColorStack ??= new Stack<Color32>();
            sizes.Clear();
            colors.Clear();
            ReadOnlySpan<char> textSpan = text.AsSpan();
            for (int i = 0; i < text.Length; i++)
            {
                while (tagIndex < tags.Count && (!tags[tagIndex].Valid || tags[tagIndex].End < i)) tagIndex++;
                if (tagIndex < tags.Count && tags[tagIndex].Start == i)
                {
                    var tag = tags[tagIndex];
                    for (int k = tag.Start; k <= tag.End; k++) items[k].Kind = TextLayout.Kind.Hidden;
                    var current = CurrentStyle(style, bold, italic);
                    var currentColor = colors.Count > 0 ? colors.Peek() : color;
                    float currentSize = sizes.Count > 0 ? sizes.Peek() : 0f;
                    switch (tag.Kind)
                    {
                        case TagKind.Bold: bold += tag.Closing ? -1 : 1; break;
                        case TagKind.Italic: italic += tag.Closing ? -1 : 1; break;
                        case TagKind.Size:
                            if (tag.Closing) sizes.Pop();
                            else sizes.Push(tag.SizeValue);
                            break;
                        case TagKind.Color:
                            if (tag.Closing) colors.Pop();
                            else colors.Push(tag.ColorValue);
                            break;
                        case TagKind.Quad:
                        {
                            // The quad takes the tag's first character; the rest of the tag is hidden.
                            ReadOnlySpan<char> valueSpan = tag.ValueLength > 0
                                ? textSpan.Slice(tag.ValueStart, tag.ValueLength)
                                : ReadOnlySpan<char>.Empty;
                            ParseQuadAttributes(valueSpan, currentSize, out float quadSize, out Rect quadUV);
                            ref var q = ref items[tag.Start];
                            q.Kind = TextLayout.Kind.Quad;
                            q.Style = current;
                            q.Color = currentColor;
                            q.TagSize = currentSize;
                            q.QuadSize = quadSize;
                            q.QuadUV = quadUV;
                            break;
                        }
                    }
                    var nextStyle = CurrentStyle(style, bold, italic);
                    var nextColor = colors.Count > 0 ? colors.Peek() : color;
                    float nextSize = sizes.Count > 0 ? sizes.Peek() : 0f;
                    for (int k = tag.Start; k <= tag.End; k++)
                    {
                        if (items[k].Kind == TextLayout.Kind.Quad) continue;
                        items[k].Style = nextStyle;
                        items[k].Color = nextColor;
                        items[k].TagSize = nextSize;
                    }
                    i = tag.End;
                    tagIndex++;
                    continue;
                }
                ref var item = ref items[i];
                item.Style = CurrentStyle(style, bold, italic);
                item.Color = colors.Count > 0 ? colors.Peek() : color;
                item.TagSize = sizes.Count > 0 ? sizes.Peek() : 0f;
                char c = text[i];
                if (c == '\n')
                {
                    item.Kind = TextLayout.Kind.Newline;
                }
                else if (char.IsHighSurrogate(c) && i + 1 < text.Length && char.IsLowSurrogate(text[i + 1]))
                {
                    item.Kind = TextLayout.Kind.Glyph;
                    item.Codepoint = char.ConvertToUtf32(c, text[i + 1]);
                    items[i + 1] = item;
                    items[i + 1].Kind = TextLayout.Kind.Hidden;
                    i++;
                }
                else if (c == '\r' || char.IsSurrogate(c))
                {
                    item.Kind = TextLayout.Kind.Hidden;
                }
                else
                {
                    item.Kind = TextLayout.Kind.Glyph;
                    item.Codepoint = c;
                }
            }
            if (tags.Capacity > MaxRetainedTagCapacity) s_Tags = null;
            if (s_Open != null && s_Open.Capacity > MaxRetainedTagCapacity) s_Open = null;
        }

        static FontStyle CurrentStyle(FontStyle style, int bold, int italic)
        {
            bool b = bold > 0 || style == FontStyle.Bold || style == FontStyle.BoldAndItalic;
            bool i = italic > 0 || style == FontStyle.Italic || style == FontStyle.BoldAndItalic;
            return b && i ? FontStyle.BoldAndItalic : b ? FontStyle.Bold : i ? FontStyle.Italic : FontStyle.Normal;
        }

        /// <summary>The tags of a text, with matched pairs (and quads) marked valid.</summary>
        static void FindTags(string text, List<Tag> tags)
        {
            ReadOnlySpan<char> span = text.AsSpan();
            for (int i = 0; i < text.Length; i++)
            {
                if (text[i] != '<') continue;
                int end = text.IndexOf('>', i + 1);
                if (end < 0) break;
                int contentStart = i + 1;
                int contentLen = end - contentStart;
                int nested = text.IndexOf('<', contentStart, contentLen);
                if (nested >= 0) continue;
                ReadOnlySpan<char> content = span.Slice(contentStart, contentLen);
                var tag = new Tag { Start = i, End = end, ValueStart = -1 };
                ReadOnlySpan<char> nameSpan;
                ReadOnlySpan<char> valueSpan = default;
                bool hasValue = false;
                if (content.Length > 0 && content[0] == '/')
                {
                    tag.Closing = true;
                    nameSpan = content.Slice(1);
                }
                else
                {
                    int eq = content.IndexOf('=');
                    int sp = content.IndexOf(' ');
                    int cut = eq >= 0 && (sp < 0 || eq < sp) ? eq : sp;
                    if (cut >= 0)
                    {
                        nameSpan = content.Slice(0, cut);
                        int valOffset = cut + (cut == eq ? 1 : 0);
                        tag.ValueStart = contentStart + valOffset;
                        tag.ValueLength = contentLen - valOffset;
                        valueSpan = content.Slice(valOffset);
                        hasValue = true;
                    }
                    else
                    {
                        nameSpan = content;
                    }
                }
                tag.Kind = MatchTagName(nameSpan);
                if (!ValidateAndParse(ref tag, hasValue, valueSpan))
                    continue;
                tags.Add(tag);
                i = end;
            }
            var open = s_Open ??= new List<int>();
            open.Clear();
            for (int t = 0; t < tags.Count; t++)
            {
                var tag = tags[t];
                if (tag.Kind == TagKind.Quad)
                {
                    if (!tag.Closing) MarkValid(tags, t);
                    continue;
                }
                if (!tag.Closing)
                {
                    open.Add(t);
                    continue;
                }
                if (open.Count > 0 && tags[open[open.Count - 1]].Kind == tag.Kind)
                {
                    MarkValid(tags, open[open.Count - 1]);
                    MarkValid(tags, t);
                    open.RemoveAt(open.Count - 1);
                }
            }
        }

        static void MarkValid(List<Tag> tags, int index)
        {
            var tag = tags[index];
            tag.Valid = true;
            tags[index] = tag;
        }

        static TagKind MatchTagName(ReadOnlySpan<char> name)
        {
            switch (name.Length)
            {
                case 1:
                    char c = name[0];
                    if (c == 'b' || c == 'B') return TagKind.Bold;
                    if (c == 'i' || c == 'I') return TagKind.Italic;
                    return TagKind.None;
                case 4:
                    if (EqualsAsciiIgnoreCase(name, "size")) return TagKind.Size;
                    if (EqualsAsciiIgnoreCase(name, "quad")) return TagKind.Quad;
                    return TagKind.None;
                case 5:
                    return EqualsAsciiIgnoreCase(name, "color") ? TagKind.Color : TagKind.None;
                case 8:
                    return EqualsAsciiIgnoreCase(name, "material") ? TagKind.Material : TagKind.None;
                default:
                    return TagKind.None;
            }
        }

        static bool ValidateAndParse(ref Tag tag, bool hasValue, ReadOnlySpan<char> value)
        {
            switch (tag.Kind)
            {
                case TagKind.Bold:
                case TagKind.Italic:
                    return tag.Closing || !hasValue;
                case TagKind.Size:
                    if (tag.Closing) return true;
                    if (!hasValue) return false;
                    float size = ParseSize(value);
                    if (size > 0f)
                    {
                        tag.SizeValue = size;
                        return true;
                    }
                    return false;
                case TagKind.Color:
                    if (tag.Closing) return true;
                    if (!hasValue) return false;
                    var parsedColor = ParseColor(value);
                    if (parsedColor.HasValue)
                    {
                        tag.ColorValue = parsedColor.Value;
                        return true;
                    }
                    return false;
                case TagKind.Material:
                    return tag.Closing || (hasValue && int.TryParse(Unquote(value), out _));
                case TagKind.Quad:
                    return !tag.Closing;
                default:
                    return false;
            }
        }

        static bool EqualsAsciiIgnoreCase(ReadOnlySpan<char> a, string lowerAscii)
        {
            if (a.Length != lowerAscii.Length) return false;
            for (int i = 0; i < a.Length; i++)
            {
                char c = a[i];
                if (c >= 'A' && c <= 'Z') c = (char)(c + 32);
                if (c != lowerAscii[i]) return false;
            }
            return true;
        }

        static ReadOnlySpan<char> Unquote(ReadOnlySpan<char> value)
        {
            value = value.Trim();
            if (value.Length >= 2 && (value[0] == '"' || value[0] == '\'') && value[value.Length - 1] == value[0])
                value = value.Slice(1, value.Length - 2);
            return value;
        }

        static float ParseSize(ReadOnlySpan<char> value)
        {
            var v = Unquote(value);
            return float.TryParse(v, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var size) ? size : -1f;
        }

        static int HexNibble(char c)
        {
            if ((uint)(c - '0') <= 9u) return c - '0';
            if ((uint)(c - 'a') <= 5u) return c - 'a' + 10;
            if ((uint)(c - 'A') <= 5u) return c - 'A' + 10;
            return -1;
        }

        static bool TryParseHexByte(char hi, char lo, out byte value)
        {
            int h = HexNibble(hi), l = HexNibble(lo);
            if ((h | l) < 0)
            {
                value = 0;
                return false;
            }
            value = (byte)((h << 4) | l);
            return true;
        }

        static Color32? TryParseNamedColor(ReadOnlySpan<char> v)
        {
            switch (v.Length)
            {
                case 3:
                    if (EqualsAsciiIgnoreCase(v, "red")) return new Color32(255, 0, 0, 255);
                    return null;
                case 4:
                    if (EqualsAsciiIgnoreCase(v, "aqua")) return new Color32(0, 255, 255, 255);
                    if (EqualsAsciiIgnoreCase(v, "blue")) return new Color32(0, 0, 255, 255);
                    if (EqualsAsciiIgnoreCase(v, "cyan")) return new Color32(0, 255, 255, 255);
                    if (EqualsAsciiIgnoreCase(v, "grey")) return new Color32(128, 128, 128, 255);
                    if (EqualsAsciiIgnoreCase(v, "lime")) return new Color32(0, 255, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "navy")) return new Color32(0, 0, 128, 255);
                    if (EqualsAsciiIgnoreCase(v, "teal")) return new Color32(0, 128, 128, 255);
                    return null;
                case 5:
                    if (EqualsAsciiIgnoreCase(v, "black")) return new Color32(0, 0, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "brown")) return new Color32(165, 42, 42, 255);
                    if (EqualsAsciiIgnoreCase(v, "green")) return new Color32(0, 128, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "olive")) return new Color32(128, 128, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "white")) return new Color32(255, 255, 255, 255);
                    return null;
                case 6:
                    if (EqualsAsciiIgnoreCase(v, "maroon")) return new Color32(128, 0, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "orange")) return new Color32(255, 165, 0, 255);
                    if (EqualsAsciiIgnoreCase(v, "purple")) return new Color32(128, 0, 128, 255);
                    if (EqualsAsciiIgnoreCase(v, "silver")) return new Color32(192, 192, 192, 255);
                    if (EqualsAsciiIgnoreCase(v, "yellow")) return new Color32(255, 255, 0, 255);
                    return null;
                case 7:
                    if (EqualsAsciiIgnoreCase(v, "fuchsia")) return new Color32(255, 0, 255, 255);
                    if (EqualsAsciiIgnoreCase(v, "magenta")) return new Color32(255, 0, 255, 255);
                    return null;
                case 8:
                    if (EqualsAsciiIgnoreCase(v, "darkblue")) return new Color32(0, 0, 160, 255);
                    return null;
                case 9:
                    if (EqualsAsciiIgnoreCase(v, "lightblue")) return new Color32(173, 216, 230, 255);
                    return null;
                default:
                    return null;
            }
        }

        internal static Color32? ParseColor(string value) =>
            value == null ? null : ParseColor(value.AsSpan());

        internal static Color32? ParseColor(ReadOnlySpan<char> value)
        {
            var v = Unquote(value);
            if (v.IsEmpty) return null;
            if (v[0] != '#') return TryParseNamedColor(v);
            if (v.Length != 7 && v.Length != 9) return null;
            if (!TryParseHexByte(v[1], v[2], out byte r)
                || !TryParseHexByte(v[3], v[4], out byte g)
                || !TryParseHexByte(v[5], v[6], out byte b))
                return null;
            byte a = 255;
            if (v.Length == 9 && !TryParseHexByte(v[7], v[8], out a))
                return null;
            return new Color32(r, g, b, a);
        }

        static void ParseQuadAttributes(ReadOnlySpan<char> value, float defaultSize, out float quadSize, out Rect quadUV)
        {
            quadSize = defaultSize;
            float x = 0f, y = 0f, width = 1f, height = 1f;
            int pos = 0;
            while (pos < value.Length)
            {
                while (pos < value.Length && value[pos] == ' ') pos++;
                if (pos >= value.Length) break;
                int start = pos;
                while (pos < value.Length && value[pos] != ' ') pos++;
                ReadOnlySpan<char> part = value.Slice(start, pos - start);
                int eq = part.IndexOf('=');
                if (eq <= 0) continue;
                ReadOnlySpan<char> attrName = part.Slice(0, eq);
                ReadOnlySpan<char> attrVal = Unquote(part.Slice(eq + 1).TrimEnd('/'));
                if (EqualsAsciiIgnoreCase(attrName, "size"))
                    quadSize = TryParseFloat(attrVal, defaultSize);
                else if (EqualsAsciiIgnoreCase(attrName, "x"))
                    x = TryParseFloat(attrVal, 0f);
                else if (EqualsAsciiIgnoreCase(attrName, "y"))
                    y = TryParseFloat(attrVal, 0f);
                else if (EqualsAsciiIgnoreCase(attrName, "width"))
                    width = TryParseFloat(attrVal, 1f);
                else if (EqualsAsciiIgnoreCase(attrName, "height"))
                    height = TryParseFloat(attrVal, 1f);
            }
            quadUV = new Rect(x, y, width, height);
        }

        static float TryParseFloat(ReadOnlySpan<char> v, float fallback) =>
            float.TryParse(v, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : fallback;
    }
}
