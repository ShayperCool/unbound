using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>
    /// A box font: units per em 1000, ascender 800, descender -200, no line gap, so at size S a line is
    /// S pixels high with the baseline 0.8 S below its top. Every glyph advances S / 2 and is a solid
    /// (S / 2) x (0.7 S) ink box on the baseline; 'I' has a left bearing of 2; spaces have no pixels.
    /// Generated dynamic-font quads also include the atlas' one-pixel character padding on each side.
    /// </summary>
    internal sealed class BoxGlyphSource : GlyphSource
    {
        internal int Renders;

        internal BoxGlyphSource()
        {
            UnitsPerEm = 1000;
            Ascender = 800;
            Descender = -200;
            LineGap = 0;
            YMax = 900;
            YMin = -250;
            Family = "Box";
        }

        internal override bool HasCharacter(int codepoint) => codepoint != 0x2603;

        internal override bool Render(int codepoint, int size, FontStyle style, int renderingMode, out RenderedGlyph glyph)
        {
            glyph = default;
            if (!HasCharacter(codepoint)) return false;
            Renders++;
            int width = size / 2, height = (int)(size * 0.7f + 0.5f);
            if (codepoint == ' ')
            {
                glyph = new RenderedGlyph { Advance = size / 2f };
                return true;
            }
            int left = codepoint == 'I' ? 2 : 0;
            if (codepoint == 'I') width = 1;
            glyph = new RenderedGlyph
            {
                Advance = size / 2f,
                Left = left,
                Top = height,
                Width = width,
                Height = height,
                Coverage = Enumerable.Repeat((byte)255, width * height).ToArray(),
            };
            return true;
        }
    }

    // The texture of a dynamic font keeps what was asked for in the current frame (Time.frameCount).
    [Collection("Frames")]
    public class TextTests
    {
        static Font BoxFont(int fontSize = 10) => new Font(new BoxGlyphSource(), fontSize, "Box");

        static TextGenerationSettings Settings(Font font, Vector2 extents, TextAnchor anchor = TextAnchor.UpperLeft, int size = 10) => new TextGenerationSettings
        {
            font = font,
            color = Color.white,
            fontSize = size,
            lineSpacing = 1f,
            richText = true,
            scaleFactor = 1f,
            fontStyle = FontStyle.Normal,
            textAnchor = anchor,
            resizeTextMinSize = 1,
            resizeTextMaxSize = 40,
            verticalOverflow = VerticalWrapMode.Overflow,
            horizontalOverflow = HorizontalWrapMode.Wrap,
            generationExtents = extents,
            pivot = new Vector2(0.5f, 0.5f),
        };

        [Theory]
        [InlineData(0f, 20f)]
        [InlineData(0.5f, 10f)]
        [InlineData(1f, 0f)]
        public void UpdatedOverflowBoundsTranslateThePivot(float pivot, float top)
        {
            var previous = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            try
            {
                var font = BoxFont();
                var settings = Settings(font, new Vector2(100, 90));
                settings.horizontalOverflow = HorizontalWrapMode.Overflow;
                settings.pivot = new Vector2(pivot, pivot);
                var gen = new TextGenerator();
                gen.Populate("AB\nI", settings);
                Assert.Equal((1f - pivot) * 90f, gen.lines[0].topY);
                settings.updateBounds = true;
                gen.Populate("AB\nI", settings);
                Assert.Equal(new Rect(0, 0, 10, 20), gen.rectExtents);
                Assert.Equal(top, gen.lines[0].topY);
                Assert.Equal(-pivot * 10f, gen.characters[0].cursorPos.x);
                // Changing the requested height no longer moves text when bounds supply that axis.
                settings.generationExtents = new Vector2(177, 153);
                gen.Populate("AB\nI", settings);
                Assert.Equal(top, gen.lines[0].topY);
            }
            finally { ProjectInfo.UnityVersion = previous; }
        }

        [Fact]
        public void BoundedGeneratorMarginDecidesTheMiddleAnchorHalfPixel()
        {
            var previous = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            try
            {
                var font = BoxFont();
                font.m_LineSpacing = 11f;
                var settings = Settings(font, new Vector2(100, 100), TextAnchor.MiddleCenter);
                settings.pivot = Vector2.zero;
                var gen = new TextGenerator();
                gen.Populate("AB\nI", settings);
                Assert.Equal(61f, gen.lines[0].topY);
                settings.pivot = new Vector2(0.5f, 0.5f);
                gen.Populate("AB\nI", settings);
                Assert.Equal(10f, gen.lines[0].topY);
            }
            finally { ProjectInfo.UnityVersion = previous; }
        }

        [Fact]
        public void GeneratorCachesTheBaseSpaceBeforeTextWithOnlyTaggedGlyphs()
        {
            var previous = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            try
            {
                var font = BoxFont();
                var gen = new TextGenerator();
                gen.Populate("<size=24>Hi</size>", Settings(font, new Vector2(100, 90)));
                Assert.True(font.GetCharacterInfo(' ', out _, 10));
                Assert.False(font.GetCharacterInfo(' ', out _, 24));
                Assert.True(font.GetCharacterInfo('H', out _, 24));
                var infos = font.characterInfo;
                Assert.Equal(' ', infos[0].index);
                Assert.Equal(10, infos[0].size);
            }
            finally { ProjectInfo.UnityVersion = previous; }
        }

        [Fact]
        public void FontMetricsScaleTheFaceAtItsSize()
        {
            var font = BoxFont(10);
            Assert.True(font.dynamic);
            Assert.Equal(10, font.fontSize);
            Assert.Equal(8, font.ascent);
            Assert.Equal(10, font.lineHeight);
            Assert.Equal(new[] { "Box" }, font.fontNames);
            Assert.Equal("Font Material", font.material.name);
            Assert.Same(font.material.mainTexture, font.material.mainTexture);
            Assert.Equal(TextureFormat.Alpha8, ((Texture2D)font.material.mainTexture).format);
            Assert.True(font.HasCharacter('A'));
            // What a dynamic font answers for a character it lacks depends on the release:
            // FontHasCharacterReleaseTests.
        }

        [Fact]
        public void EmitsFourVerticesPerVisibleCharacterInUnityOrder()
        {
            var gen = new TextGenerator();
            Assert.True(gen.Populate("AB", Settings(BoxFont(), new Vector2(100, 50))));
            // Upper left of a 100x50 rect around the pivot: x from -50, top at 25, baseline at 17.
            var v = gen.verts;
            Assert.Equal(8, v.Count);
            // Ink is x=-50..-45, y=17..24; the quad includes one pixel of atlas padding.
            Assert.Equal(new Vector3(-51, 25, 0), v[0].position); // top left
            Assert.Equal(new Vector3(-44, 25, 0), v[1].position); // top right
            Assert.Equal(new Vector3(-44, 16, 0), v[2].position); // bottom right
            Assert.Equal(new Vector3(-51, 16, 0), v[3].position); // bottom left
            Assert.Equal(new Vector3(-46, 25, 0), v[4].position);
            // The glyph's top row is at the lower v of its cell (measured, tests/projects/textmesh atlas).
            Assert.True(v[0].uv0.y < v[3].uv0.y && v[1].uv0.x > v[0].uv0.x);
            Assert.Equal(new Color32(255, 255, 255, 255), v[0].color);
            Assert.Equal(3, gen.characterCount);
            Assert.Equal(2, gen.characterCountVisible);
            Assert.Equal(new Vector2(-50, 25), gen.characters[0].cursorPos);
            Assert.Equal(5f, gen.characters[0].charWidth);
            Assert.Equal(new Vector2(-40, 25), gen.characters[2].cursorPos);
            Assert.Single(gen.lines);
            Assert.Equal(0, gen.lines[0].startCharIdx);
            Assert.Equal(10, gen.lines[0].height);
            Assert.Equal(25f, gen.lines[0].topY);
        }

        /// <summary>Generations share their scratch: a text laid out after a longer one with
        /// rich text, wrapping and best fit is laid out as on its own.</summary>
        [Fact]
        public void AGenerationAfterAnotherIsLaidOutAsAlone()
        {
            var font = BoxFont();
            var alone = new TextGenerator();
            alone.Populate("A B", Settings(font, new Vector2(100, 50)));
            var shared = new TextGenerator();
            var rich = Settings(font, new Vector2(30, 100));
            rich.richText = true;
            shared.Populate("<b>AAAA</b> <color=red>BBBB</color> CCCC DDDD\nEEEE", rich);
            Assert.True(shared.lineCount > 2);
            shared.Populate("A B", Settings(font, new Vector2(100, 50)));
            Assert.Equal(alone.verts.Select(v => (v.position, v.uv0, v.color)), shared.verts.Select(v => (v.position, v.uv0, v.color)));
            Assert.Equal(alone.characters.Select(c => (c.cursorPos, c.charWidth)), shared.characters.Select(c => (c.cursorPos, c.charWidth)));
            Assert.Equal(alone.lines.Select(l => (l.startCharIdx, l.height, l.topY)), shared.lines.Select(l => (l.startCharIdx, l.height, l.topY)));
        }

        [Fact]
        public void WhitespaceAdvancesWithoutVertices()
        {
            var gen = new TextGenerator();
            gen.Populate("A B", Settings(BoxFont(), new Vector2(100, 50)));
            Assert.Equal(8, gen.vertexCount);
            Assert.Equal(4, gen.characterCount);
            Assert.Equal(-41f, gen.verts[4].position.x);
        }

        [Fact]
        public void WrapsAfterTheLastSpaceThatFits()
        {
            var gen = new TextGenerator();
            // 10 characters of 5 pixels fit in 50.
            gen.Populate("AAAA BBBB CCCC", Settings(BoxFont(), new Vector2(50, 100)));
            Assert.Equal(new[] { 0, 10 }, gen.lines.Select(l => l.startCharIdx));
            Assert.Equal(gen.lines[0].topY - 10, gen.lines[1].topY);
            // The second line starts at the left again.
            int firstOfLine2 = 4 * 8;
            Assert.Equal(-26f, gen.verts[firstOfLine2].position.x);
        }

        [Fact]
        public void BreaksWordsLongerThanTheLine()
        {
            var gen = new TextGenerator();
            gen.Populate("AAAAAAAAAAAA", Settings(BoxFont(), new Vector2(30, 100)));
            Assert.Equal(new[] { 0, 6 }, gen.lines.Select(l => l.startCharIdx));
        }

        [Fact]
        public void NewlinesBreakLinesAndOverflowDoesNotWrap()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(10, 100));
            s.horizontalOverflow = HorizontalWrapMode.Overflow;
            gen.Populate("AAAA BBBB\nCC\n", s);
            Assert.Equal(new[] { 0, 10, 13 }, gen.lines.Select(l => l.startCharIdx));
            Assert.Equal(14, gen.characterCount);
        }

        [Fact]
        public void AlignsLinesAndTheBlock()
        {
            var gen = new TextGenerator();
            gen.Populate("AB", Settings(BoxFont(), new Vector2(100, 50), TextAnchor.MiddleCenter));
            // Block of 10x10 centered: x from -5, top at 5.
            Assert.Equal(new Vector3(-6, 5, 0), gen.verts[0].position);
            Assert.Equal(5f, gen.lines[0].topY);

            gen.Populate("AB", Settings(BoxFont(), new Vector2(100, 50), TextAnchor.LowerRight));
            Assert.Equal(new Vector3(39, -15, 0), gen.verts[0].position);
            Assert.Equal(new Vector3(51, -24, 0), gen.verts[6].position);
        }

        [Fact]
        public void AlignsByGeometryWhenAsked()
        {
            var font = BoxFont();
            var gen = new TextGenerator();
            var s = Settings(font, new Vector2(100, 50));
            gen.Populate("IA", s);
            Assert.Equal(-49f, gen.verts[0].position.x);
            s.alignByGeometry = true;
            gen.Populate("IA", s);
            // With alignByGeometry enabled, Unity 6000.0.71f1 aligns the emitted padded quad
            // bounds directly to the rect edge (-50 for a 100-wide rect centered at pivot 0.5).
            Assert.Equal(-50f, gen.verts[0].position.x);
            Assert.Equal(25f, gen.verts[0].position.y);
        }

        [Fact]
        public void TruncatesLinesThatDoNotFit()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(10, 25));
            s.verticalOverflow = VerticalWrapMode.Truncate;
            gen.Populate("AA\nBB\nCC", s);
            Assert.Equal(2, gen.lineCount);
            Assert.Equal(16, gen.vertexCount);
            Assert.Equal(7, gen.characterCount);
            s.verticalOverflow = VerticalWrapMode.Overflow;
            gen.Populate("AA\nBB\nCC", s);
            Assert.Equal(3, gen.lineCount);

            // Not even one line fits: nothing is drawn.
            s.verticalOverflow = VerticalWrapMode.Truncate;
            s.generationExtents = new Vector2(10, 9);
            gen.Populate("AA", s);
            Assert.Equal(0, gen.vertexCount);
            Assert.Equal(0, gen.characterCountVisible);
        }

        [Fact]
        public void LineSpacingSpreadsLinesButNotTheLastLine()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(100, 100));
            s.lineSpacing = 2f;
            gen.Populate("A\nB", s);
            Assert.Equal(30f, gen.GetPreferredHeight("A\nB", s));
            gen.Populate("A\nB", s);
            Assert.Equal(gen.lines[0].topY - 20, gen.lines[1].topY);
            // Settings change the distance between lines, not the face's line metrics.
            Assert.Equal(10, gen.lines[0].height);
            Assert.Equal(0f, gen.lines[0].leading);
        }

        [Fact]
        public void PreferredSizeIsTheTextBlock()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(100, 0));
            Assert.Equal(15f, gen.GetPreferredWidth("AB\nABC", s));
            Assert.Equal(20f, gen.GetPreferredHeight("AB\nABC", s));
            // The preferred height wraps at the given width.
            s.generationExtents = new Vector2(10, 0);
            Assert.Equal(30f, gen.GetPreferredHeight("AB\nABC", s));
            s.generationExtents = new Vector2(100, 0);
            // Scale factor: pixels, which Text divides by its pixelsPerUnit.
            s.scaleFactor = 2f;
            Assert.Equal(30f, gen.GetPreferredWidth("AB\nABC", s));
            Assert.Equal(10f, gen.GetPreferredHeight("", Settings(BoxFont(), Vector2.zero)));
        }

        [Fact]
        public void BestFitPicksTheLargestSizeThatFits()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(50, 100));
            s.resizeTextForBestFit = true;
            s.horizontalOverflow = HorizontalWrapMode.Overflow;
            gen.Populate("AAAAAAAAAA", s);
            Assert.Equal(10, gen.fontSizeUsedForBestFit);
            Assert.Equal(new Vector3(-21, 50, 0), gen.verts[4].position);

            // Wrapped with a bounded height: neither axis can overflow.
            s.horizontalOverflow = HorizontalWrapMode.Wrap;
            s.verticalOverflow = VerticalWrapMode.Truncate;
            s.generationExtents = new Vector2(100, 30);
            gen.Populate("AAAA AAAA AAAA AAAA", s);
            Assert.True(gen.fontSizeUsedForBestFit <= 15);
            // The bounds' padding of 1e-4 (6000.0.71f1, tests/projects/textcolor) aside.
            Assert.True(gen.rectExtents.height <= 30f + 1e-4f, $"height {gen.rectExtents.height}");
        }

        [Fact]
        public void RichTextTagsStyleAndAreHidden()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(200, 50));
            gen.Populate("<b>A</b>B<color=red>C</color><color=#00ff0080>D</color>", s);
            Assert.Equal(16, gen.vertexCount);
            Assert.Equal("<b>A</b>B<color=red>C</color><color=#00ff0080>D</color>".Length + 1, gen.characterCount);
            Assert.Equal(new Color32(255, 0, 0, 255), gen.verts[8].color);
            Assert.Equal(new Color32(0, 255, 0, 128), gen.verts[12].color);
            // Tags take no room: B follows A.
            Assert.Equal(gen.verts[0].position.x + 5, gen.verts[4].position.x);

            // Unclosed or unknown tags are text.
            gen.Populate("<b>A", s);
            Assert.Equal(16, gen.vertexCount);
            gen.Populate("<x>A</x>", s);
            Assert.Equal(32, gen.vertexCount);
            s.richText = false;
            gen.Populate("<b>A</b>", s);
            Assert.Equal(32, gen.vertexCount);
        }

        [Fact]
        public void SizeTagsMakeTheLineTaller()
        {
            var gen = new TextGenerator();
            var s = Settings(BoxFont(), new Vector2(200, 100));
            Assert.Equal(20f, gen.GetPreferredHeight("<size=20>A</size>B", s));
            gen.Populate("<size=20>A</size>B", s);
            // Both sit on one baseline, 16 below the top (the larger ascent).
            Assert.Equal(gen.verts[3].position.y, gen.verts[7].position.y);
            Assert.Equal(gen.lines[0].topY - 16 - 1, gen.verts[3].position.y);
            Assert.Equal(16f, gen.verts[0].position.y - gen.verts[3].position.y); // 14 ink + 2 padding
        }

        [Fact]
        public void CachesUntilTheInputChangesOrIsInvalidated()
        {
            var source = new BoxGlyphSource();
            var font = new Font(source, 10, "Box");
            var gen = new TextGenerator();
            var s = Settings(font, new Vector2(100, 50));
            gen.Populate("AB", s);
            var verts = gen.GetVerticesArray();
            Assert.True(gen.Populate("AB", s));
            Assert.Equal(verts, gen.GetVerticesArray());
            s.color = Color.red;
            gen.Populate("AB", s);
            Assert.Equal(new Color32(255, 0, 0, 255), gen.verts[0].color);
            Assert.True(new TextGenerationSettings { pivot = Vector2.one }.Equals(new TextGenerationSettings { pivot = Vector2.one }));
            Assert.False(new TextGenerationSettings { fontSize = 1 }.Equals(new TextGenerationSettings { fontSize = 2 }));
        }

        [Fact]
        public void RequestedCharactersHaveCharacterInfo()
        {
            var font = BoxFont();
            Assert.False(font.GetCharacterInfo('A', out _, 10));
            font.RequestCharactersInTexture("A ", 10);
            Assert.True(font.GetCharacterInfo('A', out var info, 10));
            Assert.Equal('A', info.index);
            Assert.Equal(10, info.size);
            Assert.Equal(5, info.advance);
            // Measured (tests/projects/textmesh characterInfo): the metrics and uvs include the
            // atlas' one-pixel padding on every side, as the drawn quads do.
            Assert.Equal(7, info.glyphWidth);
            Assert.Equal(9, info.glyphHeight);
            Assert.Equal(-1, info.bearing);
            Assert.Equal(-1, info.minY);
            Assert.Equal(8, info.maxY);
            Assert.Equal(-1, info.minX);
            Assert.Equal(6, info.maxX);
            var texture = font.material.mainTexture;
            Assert.Equal(7f, (info.uvTopRight.x - info.uvBottomLeft.x) * texture.width, 3);
            // The uv rect runs down the texture: its top is at the lower v (measured).
            Assert.Equal(-9f, (info.uvTopRight.y - info.uvBottomLeft.y) * texture.height, 3);
            Assert.True(font.GetCharacterInfo(' ', out var space, 10));
            Assert.Equal(5, space.advance);
            // A requested space gets an empty cell: its padding (measured).
            Assert.Equal(2f, (space.uvTopRight.x - space.uvBottomLeft.x) * texture.width, 3);
            // The size asked for is answered, 0 for the font's own size (measured).
            font.RequestCharactersInTexture("A");
            Assert.True(font.GetCharacterInfo('A', out var own));
            Assert.Equal(0, own.size);
            Assert.False(font.GetCharacterInfo('A', out _, 10, FontStyle.Bold));
            Assert.Contains(font.characterInfo, c => c.index == 'A');
        }

        [Fact]
        public void CharacterInfoPropertiesEditTheRects()
        {
            var info = new CharacterInfo();
            info.minX = 1;
            info.maxX = 6;
            info.maxY = 8;
            info.minY = -2;
            Assert.Equal(1, info.bearing);
            Assert.Equal(5, info.glyphWidth);
            Assert.Equal(10, info.glyphHeight);
            info.advance = 7;
            Assert.Equal(7, info.advance);
            info.uvBottomLeft = new Vector2(0.1f, 0.2f);
            info.uvTopRight = new Vector2(0.3f, 0.5f);
            Assert.Equal(new Vector2(0.1f, 0.5f), info.uvTopLeft);
            Assert.Equal(new Vector2(0.3f, 0.2f), info.uvBottomRight);
        }

        /// <summary>A full texture is reset: it keeps the characters asked for in this frame, grows
        /// when the area they need at the current density exceeds it, and raises textureRebuilt; the
        /// characters of earlier frames are dropped (measured, tests/projects/textmesh atlas).</summary>
        [Fact]
        public void AFullTextureKeepsThisFramesCharactersAndRaisesTextureRebuilt()
        {
            var font = BoxFont();
            var rebuilt = new List<Font>();
            void OnRebuilt(Font f) { if (f == font) rebuilt.Add(f); }
            Font.textureRebuilt += OnRebuilt;
            int frame = Time.s_FrameCount;
            try
            {
                font.RequestCharactersInTexture("AB", 10);
                Assert.Empty(rebuilt);
                Time.s_FrameCount = frame + 1;
                // 52x72 cells (50x70 glyphs and padding): two in each 128-texel block of the font's
                // size, eight in 256x256; twelve do not fit.
                font.RequestCharactersInTexture("CDEFGHIJKLMN", 100);
                Assert.Equal(new[] { font }, rebuilt);
                var texture = (Texture2D)font.material.mainTexture;
                Assert.Equal(256, texture.width);
                Assert.Equal(512, texture.height);
                Assert.True(font.GetCharacterInfo('C', out _, 100));
                Assert.True(font.GetCharacterInfo('N', out _, 100));
                Assert.False(font.GetCharacterInfo('A', out _, 10));
                // Asked for again, they are put back without a rebuild.
                font.RequestCharactersInTexture("AB", 10);
                Assert.Single(rebuilt);
                Assert.True(font.GetCharacterInfo('A', out _, 10));
            }
            finally
            {
                Time.s_FrameCount = frame;
                Font.textureRebuilt -= OnRebuilt;
            }
        }

        /// <summary>A reset grows the texture at once to the area the kept characters need at the
        /// density the full texture had (their squared sizes per texel, 1.1 times over), not a side
        /// at a time: the rule measured in tests/projects/textmesh atlas2, pinned here on synthetic
        /// glyphs.</summary>
        [Fact]
        public void AResetGrowsToTheEstimatedAreaAtOnce()
        {
            var font = BoxFont();
            var rebuilt = new List<Font>();
            void OnRebuilt(Font f) { if (f == font) rebuilt.Add(f); }
            Font.textureRebuilt += OnRebuilt;
            try
            {
                font.RequestCharactersInTexture("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", 90);
                var texture = (Texture2D)font.material.mainTexture;
                Assert.Single(rebuilt);
                Assert.Equal((1024, 1024), (texture.width, texture.height));
            }
            finally { Font.textureRebuilt -= OnRebuilt; }
        }

        /// <summary>A text laid out from Font.textureRebuilt while another generation grows the
        /// font's texture (uGUI regenerates its texts so): both come out as they would alone.</summary>
        [Fact]
        public void AGenerationInsideAnotherKeepsBothLayouts()
        {
            var font = BoxFont();
            var settings = Settings(font, new Vector2(2000, 200));
            settings.fontSize = 100;
            font.RequestCharactersInTexture("ABCDEFGHIJKL", 100);
            var inner = new TextGenerator();
            void OnRebuilt(Font f) => inner.Populate("AB", settings);
            Font.textureRebuilt += OnRebuilt;
            var outer = new TextGenerator();
            // Twelve 52x72 cells fill the first block of the grown texture; eighteen more do not fit.
            const string longer = "MNOPQRSTUVWXYZmnop";
            try { outer.Populate(longer, settings); }
            finally { Font.textureRebuilt -= OnRebuilt; }
            Assert.Equal(8, inner.vertexCount);
            var innerAlone = new TextGenerator();
            innerAlone.Populate("AB", settings);
            var outerAlone = new TextGenerator();
            outerAlone.Populate(longer, settings);
            Assert.Equal(innerAlone.verts.Select(v => (v.position, v.uv0)), inner.verts.Select(v => (v.position, v.uv0)));
            Assert.Equal(outerAlone.verts.Select(v => (v.position, v.uv0)), outer.verts.Select(v => (v.position, v.uv0)));
            Assert.Equal(72, outer.vertexCount);
        }

        [Fact]
        public void MissingCharactersTakeNoRoom()
        {
            var gen = new TextGenerator();
            gen.Populate("A☃B", Settings(BoxFont(), new Vector2(100, 50)));
            Assert.Equal(8, gen.vertexCount);
            Assert.Equal(-46f, gen.verts[4].position.x);
        }

        [Fact]
        public void NoFontIsAnError()
        {
            var gen = new TextGenerator();
            Assert.False(gen.Populate("A", new TextGenerationSettings()));
            Assert.Equal(0, gen.vertexCount);
        }

        [Fact]
        public void SurrogatePairsAreOneCharacter()
        {
            var gen = new TextGenerator();
            gen.Populate("A\U0001F600B", Settings(BoxFont(), new Vector2(100, 50)));
            Assert.Equal(12, gen.vertexCount);
            Assert.Equal(5, gen.characterCount);
            Assert.Equal(0f, gen.characters[2].charWidth);
        }
    }

    /// <summary>Font.HasCharacter of a dynamic font in the measured release (Unity 6000.0.71f1,
    /// tests/projects/glyphraster) and outside it.</summary>
    [Collection("Project release")]
    public class FontHasCharacterReleaseTests
    {
        [Fact]
        public void ADynamicFontHasEveryCharacterAboveTheControlsInTheMeasuredRelease()
        {
            string version = ProjectInfo.UnityVersion;
            try
            {
                var font = new Font(new BoxGlyphSource(), 10, "Box");
                ProjectInfo.UnityVersion = "6000.0.71f1";
                Assert.True(font.HasCharacter('A'));
                Assert.True(font.HasCharacter('\u2603'));
                Assert.True(font.HasCharacter(' '));
                Assert.True(font.HasCharacter('\ufffe'));
                Assert.False(font.HasCharacter('\u001f'));
                Assert.False(font.HasCharacter('\0'));
                // Another release keeps asking the face.
                ProjectInfo.UnityVersion = "6000.1.0f1";
                Assert.False(font.HasCharacter('\u2603'));
                Assert.True(font.HasCharacter('A'));
            }
            finally { ProjectInfo.UnityVersion = version; }
        }
    }
}
