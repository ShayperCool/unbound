using System;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>
    /// Regression tests for legacy UnityEngine.UI.Text / TextGenerator rounding, BestFit sizing,
    /// alignByGeometry bounds, mixed rich-text size line stepping, and ascentCalculationMode=2
    /// descender metrics, matching Unity 6000.0.71f1 Editor captures.
    /// </summary>
    [Collection("Frames")]
    public class TextGeneratorRoundingAndBestFitTests
    {
        /// <summary>
        /// Synthetic face matching the Unity 6000.0.71f1 half-integer descent probe:
        /// UnitsPerEm = 2048, Ascender = 1915, Descender = -512 (-0.25 * UPM, so sizes 4k+2 yield
        /// exact -N.5 descents), YMax = 2007, YMin = -621, LineGap = 0.
        /// </summary>
        sealed class HalfDescentGlyphSource : GlyphSource
        {
            internal HalfDescentGlyphSource()
            {
                UnitsPerEm = 2048;
                Ascender = 1915;
                Descender = -512;
                LineGap = 0;
                YMax = 2007;
                YMin = -621;
                Family = "HalfDesc";
            }

            internal override bool HasCharacter(int codepoint) => true;

            internal override bool Render(int codepoint, int size, FontStyle style, int renderingMode, out RenderedGlyph glyph)
            {
                int adv = Math.Max(1, (int)MathF.Floor(size * 0.5f + 0.5f));
                if (codepoint == ' ')
                {
                    glyph = new RenderedGlyph { Advance = adv };
                    return true;
                }
                int w = Math.Max(1, adv - 1);
                int h = Math.Max(1, (int)MathF.Floor(size * 0.7f + 0.5f));
                int left = codepoint == 'I' ? 2 : 0;
                if (codepoint == 'I') w = Math.Max(1, w / 2);
                glyph = new RenderedGlyph
                {
                    Advance = adv,
                    Left = left,
                    Top = h,
                    Width = w,
                    Height = h,
                    Coverage = Enumerable.Repeat((byte)255, w * h).ToArray(),
                };
                return true;
            }
        }

        static Font MakeHalfDescFont(int fontSize = 16, int ascentCalculationMode = 1)
        {
            var font = new Font();
            font.InitFromSource(new HalfDescentGlyphSource(), fontSize, "HalfDesc", ascentCalculationMode);
            return font;
        }

        static TextGenerationSettings MakeSettings(Font font, Vector2 extents, TextAnchor anchor = TextAnchor.MiddleCenter, int size = 16) =>
            new TextGenerationSettings
            {
                font = font,
                color = Color.white,
                fontSize = size,
                lineSpacing = 1f,
                richText = true,
                scaleFactor = 1f,
                fontStyle = FontStyle.Normal,
                textAnchor = anchor,
                resizeTextForBestFit = false,
                resizeTextMinSize = 1,
                resizeTextMaxSize = 100,
                verticalOverflow = VerticalWrapMode.Truncate,
                horizontalOverflow = HorizontalWrapMode.Wrap,
                generationExtents = extents,
                pivot = new Vector2(0.5f, 0.5f),
            };

        [Fact]
        public void HalfIntegerNegativeDescent_RoundsSignedTowardPositiveInfinity_AndMatchesAnchors()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            // Size 50: raw descent = -512/2048 * 50 = -12.5.
            // Signed rounding Floor(-12.5 + 0.5) = -12 -> depth = 12 (not 13).
            // Raw ascent = 1915/2048 * 50 = 46.75293 -> 47; raw lineSpacing = 2427/2048 * 50 = 59.25293 -> 59.
            // Therefore height = 47 + 12 = 59, leading = 59 - 59 = 0.
            var s50 = MakeSettings(font, new Vector2(300f, 100f), TextAnchor.MiddleCenter, size: 50);
            gen.Populate("12345", s50);
            Assert.Equal(1, gen.lineCount);
            Assert.Equal(59, gen.lines[0].height);
            Assert.Equal(0, gen.lines[0].leading);
            Assert.Equal(29f, gen.lines[0].topY);

            // UpperLeft and LowerRight controls at size 50.
            s50.textAnchor = TextAnchor.UpperLeft;
            gen.Populate("12345", s50);
            Assert.Equal(50f, gen.lines[0].topY);

            s50.textAnchor = TextAnchor.LowerRight;
            gen.Populate("12345", s50);
            Assert.Equal(9f, gen.lines[0].topY);

            // Size 14: raw descent = -3.5 -> signed -3 (depth 3); raw ascent = 13.09 -> 13;
            // height = 16, raw lineSpacing = 16.59 -> 17, leading = 17 - 16 = 1.
            var s14 = MakeSettings(font, new Vector2(300f, 100f), TextAnchor.MiddleCenter, size: 14);
            gen.Populate("12345", s14);
            Assert.Equal(16, gen.lines[0].height);
            Assert.Equal(1, gen.lines[0].leading);
            Assert.Equal(8f, gen.lines[0].topY);

            // Control: non-half-integer descents (-3.25 at size 13 -> depth 3, -3.75 at size 15 -> depth 4).
            // Size 13: lineSpacing = 15.40 -> height 15, ascent 12, depth 3 -> leading = 0.
            var s13 = MakeSettings(font, new Vector2(300f, 100f), TextAnchor.MiddleCenter, size: 13);
            gen.Populate("12345", s13);
            Assert.Equal(15, gen.lines[0].height);
            Assert.Equal(0, gen.lines[0].leading);

            // Size 15: lineSpacing = 17.78 -> height (int)=17, Round=18, ascent 14, depth 4 -> leading = 18 - 14 - 4 = 0.
            var s15 = MakeSettings(font, new Vector2(300f, 100f), TextAnchor.MiddleCenter, size: 15);
            gen.Populate("12345", s15);
            Assert.Equal(17, gen.lines[0].height);
            Assert.Equal(0, gen.lines[0].leading);
        }

        [Fact]
        public void HorizontalOffsetRounding_HandlesFractionalExtentsPivotsAndScaleFactor()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            // Fractional extent 100.3 with pivot 0.5:
            // Unity globalOffsetX = Round((align - pivot.x) * (ext.x + 1e-4)).
            // Left: Round(-0.5 * 100.3001) = -50 (NOT Floor(-50.15) = -51).
            var sLeft = MakeSettings(font, new Vector2(100.3f, 50.3f), TextAnchor.MiddleLeft, size: 16);
            gen.Populate("123", sLeft);
            Assert.Equal(-50f, gen.characters[0].cursorPos.x);

            // Right: Round(+0.5 * 100.3001) = +50; line width = 3 * 8 = 24 -> x0 = -24 + 50 = 26.
            var sRight = MakeSettings(font, new Vector2(100.3f, 50.3f), TextAnchor.LowerRight, size: 16);
            gen.Populate("123", sRight);
            Assert.Equal(26f, gen.characters[0].cursorPos.x);

            // Fractional extent 100.7 with pivot 0.5:
            // Left: Round(-0.5 * 100.7001) = Round(-50.35005) = -50.
            var sLeft7 = MakeSettings(font, new Vector2(100.7f, 50.7f), TextAnchor.UpperLeft, size: 16);
            gen.Populate("123", sLeft7);
            Assert.Equal(-50f, gen.characters[0].cursorPos.x);

            // Fractional pivot 0.3 with extent 100:
            // Left: Round(-0.3 * 100.0001) = -30. Center: Round(0.2 * 100.0001) = 20 -> x0 = -12 + 20 = 8.
            var sPivot = MakeSettings(font, new Vector2(100f, 50f), TextAnchor.MiddleCenter, size: 16);
            sPivot.pivot = new Vector2(0.3f, 0.7f);
            gen.Populate("123", sPivot);
            Assert.Equal(8f, gen.characters[0].cursorPos.x);

            // Non-integer scaleFactor = 2.625f with extent 100 -> scaled extent = 262.5f.
            // MiddleLeft: Round(-0.5 * 262.5001) = -131 (NOT Floor(-131.25) = -132).
            var sScale = MakeSettings(font, new Vector2(100f, 50f), TextAnchor.MiddleLeft, size: 16);
            sScale.scaleFactor = 2.625f;
            gen.Populate("123", sScale);
            Assert.Equal(-131f, gen.characters[0].cursorPos.x);
        }

        [Fact]
        public void BestFit_TightHeightAndTrailingSpaceAndScaleFactor_MatchUnity6000()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            // Tight height 16: at size 14, ascent=13, descent=-3.5 -> depth=3 -> height=16 <= 16.0001.
            // Previously depth rounded to 4 (height=17), shrinking BestFit to 13.
            var sH = MakeSettings(font, new Vector2(300f, 16f), TextAnchor.MiddleCenter, size: 16);
            sH.resizeTextForBestFit = true;
            sH.resizeTextMinSize = 6;
            sH.resizeTextMaxSize = 60;
            gen.Populate("12345", sH);
            Assert.Equal(14, gen.fontSizeUsedForBestFit);
            Assert.Equal(16, gen.lines[0].height);
            Assert.Equal(8f, gen.lines[0].topY);

            // Tight width with trailing space: trailing whitespace does not cause overflow in BestFit.
            // "12345 " (5 glyphs + 1 trailing space) fits at the exact same BestFit size as "12345".
            var sTrail = MakeSettings(font, new Vector2(80f, 100f), TextAnchor.MiddleCenter, size: 16);
            sTrail.resizeTextForBestFit = true;
            sTrail.resizeTextMinSize = 6;
            sTrail.resizeTextMaxSize = 60;
            gen.Populate("12345", sTrail);
            int fitNoSpace = gen.fontSizeUsedForBestFit;
            gen.Populate("12345 ", sTrail);
            int fitTrailingSpace = gen.fontSizeUsedForBestFit;
            gen.Populate("12345X", sTrail);
            int fitSixGlyphs = gen.fontSizeUsedForBestFit;
            Assert.Equal(fitNoSpace, fitTrailingSpace);
            Assert.True(fitSixGlyphs < fitTrailingSpace,
                $"Control: replacing trailing space with visible glyph must shrink BestFit ({fitSixGlyphs} < {fitTrailingSpace}).");

            // Non-integer scaleFactor = 2.625f BestFit in height 14 -> scaled height 36.7501.
            // Size 30: ascent=28, descent=-7.5 -> depth=7 -> height=35 <= 36.7501; size 31: ascent=29, depth=8 -> height=37 > 36.7501.
            var sSf = MakeSettings(font, new Vector2(120f, 14f), TextAnchor.MiddleCenter, size: 16);
            sSf.scaleFactor = 2.625f;
            sSf.resizeTextForBestFit = true;
            sSf.resizeTextMinSize = 6;
            sSf.resizeTextMaxSize = 60;
            gen.Populate("12345", sSf);
            Assert.Equal(30, gen.fontSizeUsedForBestFit);
            Assert.Equal(35, gen.lines[0].height);
            Assert.Equal(17f, gen.lines[0].topY);
        }

        [Fact]
        public void AlignByGeometry_AlignsPaddedQuadBoundsHorizontallyAndVertically_WithFalseControl()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            // Control: alignByGeometry = false uses typographic line top/advance.
            var s = MakeSettings(font, new Vector2(101f, 51f), TextAnchor.UpperLeft, size: 24);
            s.alignByGeometry = false;
            gen.Populate("IAB", s);
            float typographicLeftX = gen.verts[0].position.x;
            float typographicTopY = gen.verts[0].position.y;
            Assert.Equal(26f, gen.lines[0].topY);
            Assert.True(typographicLeftX > -51f, "Control: 'I' has positive left bearing so typographic placement sits inset from rect left.");
            Assert.True(typographicTopY < 26f, "Control: glyph top sits below typographic ascent line.");

            // alignByGeometry = true aligns exact emitted padded quad edges to rect bounds.
            // Rect 101x51 centered at pivot 0.5 -> left = Round(-50.50005) = -51, right = +51, top = +26, bottom = -25.
            s.alignByGeometry = true;
            gen.Populate("IAB", s);
            Assert.Equal(-51f, gen.verts[0].position.x);
            Assert.Equal(26f, gen.verts[0].position.y);

            // LowerRight: rightmost quad vertex lands on +51, bottommost lands on -Round(0.5 * 51.0001) = -26.
            s.textAnchor = TextAnchor.LowerRight;
            gen.Populate("IAB", s);
            float maxX = gen.verts.Max(v => v.position.x);
            float minY = gen.verts.Min(v => v.position.y);
            Assert.Equal(51f, maxX);
            Assert.Equal(-26f, minY);

            // Multi-line MiddleCenter with alignByGeometry = true centers emitted quad bounds.
            s.textAnchor = TextAnchor.MiddleCenter;
            s.verticalOverflow = VerticalWrapMode.Overflow;
            gen.Populate("IA\nB", s);
            float mlMinY = gen.verts.Min(v => v.position.y);
            float mlMaxY = gen.verts.Max(v => v.position.y);
            Assert.True(MathF.Abs((mlMinY + mlMaxY) * 0.5f) <= 1f,
                $"Multi-line MiddleCenter geometry bounds [{mlMinY}, {mlMaxY}] must center around y=0.");
        }

        [Fact]
        public void MixedRichTextSizes_KeepBaseLineHeightAndStepByNeighborAscentPlusDescent()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            var s = MakeSettings(font, new Vector2(200f, 200f), TextAnchor.UpperLeft, size: 16);
            s.verticalOverflow = VerticalWrapMode.Overflow;
            s.lineSpacing = 1.25f;

            // Line 0 has size 12 (< base 16) -> keeps base size 16 height (18, leading -1).
            // Line 1 has size 25 (> base 16) -> expands to size 25 height (29, leading 0).
            // Line 2 has size 15 (< base 16) -> keeps base size 16 height (18, leading -1).
            gen.Populate("<size=12>A</size>\n<size=25>B</size>\n<size=15>C</size>", s);
            Assert.Equal(3, gen.lineCount);
            Assert.Equal(18, gen.lines[0].height);
            Assert.Equal(29, gen.lines[1].height);
            Assert.Equal(18, gen.lines[2].height);
            Assert.Equal(100f, gen.lines[0].topY);

            // Baseline step from line 0 (descent=4) to line 1 (ascent=23, leading=Round(29.63)-23-6=1):
            // Round((23 + 4 + 1) * 1.25) = Round(35) = 35 -> baseline1 = (100 - 15) - 35 = 50 -> top1 = 50 + 23 = 73.
            Assert.Equal(73f, gen.lines[1].topY);
            // Baseline step from line 1 (descent=6) to line 2 (ascent=15, leading=Round(18.96)-15-4=0):
            // Round((15 + 6 + 0) * 1.25) = Round(26.25) = 26 -> baseline2 = 50 - 26 = 24 -> top2 = 24 + 15 = 39.
            Assert.Equal(39f, gen.lines[2].topY);
            // Empty line inside a larger size tag preserves the active tag size (line 1 height matches size 30).
            gen.Populate("<size=30>A\n\nB</size>", s);
            Assert.Equal(3, gen.lineCount);
            Assert.Equal(gen.lines[0].height, gen.lines[1].height);
            Assert.True(gen.lines[1].height > 18, "Empty line inside <size=30> must inherit size 30 rather than shrinking to base size 16.");
        }

        [Fact]
        public void AlignByGeometry_WhitespaceOnlyAndCustomNonDynamicFont_HandleNoGeometryAndZeroPad()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();

            // Whitespace-only lines have no geometry; must populate cleanly without NaN or throwing.
            var s = MakeSettings(font, new Vector2(100f, 50f), TextAnchor.MiddleCenter, size: 16);
            s.alignByGeometry = true;
            s.verticalOverflow = VerticalWrapMode.Overflow;
            Assert.True(gen.Populate("   ", s));
            Assert.Equal(1, gen.lineCount);
            Assert.Equal(0, gen.vertexCount);

            Assert.True(gen.Populate("IA\n   \nB", s));
            Assert.Equal(3, gen.lineCount);
            Assert.True(gen.vertexCount > 0);
            Assert.All(gen.verts, v => Assert.False(float.IsNaN(v.position.x) || float.IsNaN(v.position.y)));

            // Custom non-dynamic font (m_Source == null) has 0 atlas padding on emitted quads.
            var custom = new Font("CustomNoPad")
            {
                m_Ascent = 12f,
                m_Descent = -4f,
                m_LineSpacing = 16f,
                m_FontSize = 16f,
                characterInfo = new[]
                {
                    new CharacterInfo { index = 'A', minX = 2, maxX = 10, minY = 0, maxY = 10, advance = 12 },
                },
            };
            var sc = MakeSettings(custom, new Vector2(100f, 50f), TextAnchor.UpperLeft, size: 16);
            sc.alignByGeometry = true;
            Assert.True(gen.Populate("A", sc));
            Assert.Equal(-50f, gen.verts[0].position.x);
            Assert.Equal(-42f, gen.verts[1].position.x);
            Assert.Equal(25f, gen.verts[0].position.y);
            Assert.Equal(15f, gen.verts[2].position.y);
        }

        [Fact]
        public void AscentCalculationMode2_UsesFaceBoundingBoxYMinForDescent()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            // HalfDescentGlyphSource has Descender = -512, YMin = -621, Ascender = 1915, YMax = 2007.
            var mode1 = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var mode2 = MakeHalfDescFont(16, ascentCalculationMode: 2);

            var gen = new TextGenerator();
            var s1 = MakeSettings(mode1, new Vector2(200f, 100f), TextAnchor.MiddleCenter, size: 50);
            gen.Populate("12345", s1);
            int heightMode1 = gen.lines[0].height;
            float leadingMode1 = gen.lines[0].leading;
            float topMode1 = gen.lines[0].topY;

            var s2 = MakeSettings(mode2, new Vector2(200f, 100f), TextAnchor.MiddleCenter, size: 50);
            gen.Populate("12345", s2);
            int heightMode2 = gen.lines[0].height;
            float leadingMode2 = gen.lines[0].leading;
            float topMode2 = gen.lines[0].topY;

            // Both modes keep lineSpacing = (Ascender - Descender) * scale = 59.
            // Mode 1: ascent=47, descent=12 -> leading = 59 - 47 - 12 = 0, topY = 29 (Unity 6000.0.71f1).
            // Mode 2: ascent=49 (YMax), descent=15 (YMin) -> leading = 59 - 49 - 15 = -5, topY = 32 (Unity 6000.0.71f1).
            Assert.Equal(59, heightMode1);
            Assert.Equal(0f, leadingMode1);
            Assert.Equal(29f, topMode1);

            Assert.Equal(59, heightMode2);
            Assert.Equal(-5f, leadingMode2);
            Assert.Equal(32f, topMode2);
        }

        [Fact]
        public void UnmeasuredRelease_KeepsUnmeasuredBoundsPivotFallback()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var font = MakeHalfDescFont(16, ascentCalculationMode: 1);
            var gen = new TextGenerator();
            var s = MakeSettings(font, new Vector2(100f, 50f), TextAnchor.UpperLeft, size: 16);
            s.horizontalOverflow = HorizontalWrapMode.Overflow;
            s.verticalOverflow = VerticalWrapMode.Overflow;
            s.updateBounds = true;
            s.pivot = new Vector2(0.5f, 0.5f);
            Assert.True(gen.Populate("AB", s));
            // On unmeasured families, updated overflow bounds do not replace the generation extents
            // for pivot translation along either X or Y.
            Assert.Equal(-50f, gen.characters[0].cursorPos.x);
            Assert.Equal(25f, gen.lines[0].topY);
        }
    }
}
