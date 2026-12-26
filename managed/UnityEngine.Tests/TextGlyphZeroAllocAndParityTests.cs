using System;
using System.Collections.Generic;
using System.Diagnostics;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using Xunit;
using Xunit.Abstractions;
using CoreTextAlignment = UnityEngine.TextCore.Text.TextAlignment;
using CoreTextGenerationSettings = UnityEngine.TextCore.Text.TextGenerationSettings;
using CoreTextGenerator = UnityEngine.TextCore.Text.TextGenerator;
using CoreTextInfo = UnityEngine.TextCore.Text.TextInfo;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public sealed class TextGlyphZeroAllocAndParityTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<UnityEngine.Object> m_Cleanup = new List<UnityEngine.Object>();

        public TextGlyphZeroAllocAndParityTests(ITestOutputHelper output) => m_Output = output;

        public void Dispose()
        {
            for (int i = m_Cleanup.Count - 1; i >= 0; i--)
                if (m_Cleanup[i] != null) UnityEngine.Object.DestroyImmediate(m_Cleanup[i]);
            m_Cleanup.Clear();
        }

        T Track<T>(T obj) where T : UnityEngine.Object
        {
            m_Cleanup.Add(obj);
            return obj;
        }

        static Font MakeBoxFont(int fontSize = 14) => new Font(new BoxGlyphSource(), fontSize, "Box");

        static UnityEngine.TextGenerationSettings LegacySettings(Font font, bool richText = true, int size = 14) =>
            new UnityEngine.TextGenerationSettings
            {
                font = font,
                color = Color.white,
                fontSize = size,
                lineSpacing = 1f,
                richText = richText,
                scaleFactor = 1f,
                fontStyle = FontStyle.Normal,
                textAnchor = TextAnchor.UpperLeft,
                resizeTextMinSize = 1,
                resizeTextMaxSize = 40,
                verticalOverflow = VerticalWrapMode.Overflow,
                horizontalOverflow = HorizontalWrapMode.Wrap,
                generationExtents = new Vector2(400f, 120f),
                pivot = new Vector2(0.5f, 0.5f),
            };

        FontAsset MakeStaticTextCoreFont(bool includeMarks = false)
        {
            var asset = Track(ScriptableObject.CreateInstance<FontAsset>());
            asset.name = "PerfTestFont";
            asset.version = "1.1.0";
            asset.faceInfo = new FaceInfo
            {
                familyName = "PerfTest",
                styleName = "Regular",
                faceIndex = 0,
                pointSize = 32f,
                scale = 1f,
                unitsPerEM = 1000,
                lineHeight = 38f,
                ascentLine = 28f,
                capLine = 24f,
                meanLine = 16f,
                baseline = 0f,
                descentLine = -8f,
                superscriptOffset = 28f,
                superscriptSize = 0.5f,
                subscriptOffset = -8f,
                subscriptSize = 0.5f,
                underlineOffset = -3f,
                underlineThickness = 2f,
                strikethroughOffset = 8f,
                strikethroughThickness = 2f,
                tabWidth = 16f,
            };
            asset.atlasPopulationMode = AtlasPopulationMode.Static;
            asset.atlasWidth = 512;
            asset.atlasHeight = 512;
            asset.atlasPadding = 4;
            asset.atlasRenderMode = GlyphRenderMode.SDFAA;
            asset.regularStyleWeight = 0f;
            asset.regularStyleSpacing = 0f;
            asset.boldStyleWeight = 0.75f;
            asset.boldStyleSpacing = 7f;
            asset.italicStyleSlant = 35;
            asset.tabMultiple = 10;

            var atlas = Track(new Texture2D(16, 16, TextureFormat.Alpha8, false));
            asset.atlasTextures = new[] { atlas };
            var material = Track(new Material(TextShaderUtilities.ShaderRef_MobileSDF));
            material.SetTexture(TextShaderUtilities.ID_MainTex, atlas);
            material.SetFloat(TextShaderUtilities.ID_GradientScale, asset.atlasPadding + 1);
            asset.material = material;

            uint nextGlyph = 1;
            void AddChar(uint unicode, float advance = 18f, float width = 16f, float height = 22f, float bearingY = 22f)
            {
                uint gid = nextGlyph++;
                var glyph = new Glyph(gid, new GlyphMetrics(width, height, 1f, bearingY, advance), new GlyphRect(4, 4, 16, 22), 1f, 0);
                asset.glyphTable.Add(glyph);
                asset.characterTable.Add(new Character(unicode, asset, glyph));
            }

            AddChar(' ', 10f, 0f, 0f, 0f);
            for (uint c = 33; c <= 126; c++) AddChar(c);
            AddChar(0x0301, 0f, 8f, 8f, 30f); // combining acute
            AddChar(0x0302, 0f, 8f, 8f, 34f); // combining circumflex
            AddChar(0x2026, 22f, 20f, 6f, 6f); // ellipsis

            if (includeMarks)
            {
                uint glyphA = asset.characterTable.Find(c => c.unicode == 'A').glyphIndex;
                uint glyphM1 = asset.characterTable.Find(c => c.unicode == 0x0301).glyphIndex;
                uint glyphM2 = asset.characterTable.Find(c => c.unicode == 0x0302).glyphIndex;
                asset.fontFeatureTable.MarkToBaseAdjustmentRecords.Add(new MarkToBaseAdjustmentRecord
                {
                    baseGlyphID = glyphA,
                    markGlyphID = glyphM1,
                    baseGlyphAnchorPoint = new GlyphAnchorPoint { xCoordinate = 9f, yCoordinate = 26f },
                    markPositionAdjustment = new MarkPositionAdjustment(2f, 4f),
                });
                asset.fontFeatureTable.MarkToMarkAdjustmentRecords.Add(new MarkToMarkAdjustmentRecord
                {
                    baseMarkGlyphID = glyphM1,
                    combiningMarkGlyphID = glyphM2,
                    baseMarkGlyphAnchorPoint = new GlyphAnchorPoint { xCoordinate = 5f, yCoordinate = 14f },
                    combiningMarkPositionAdjustment = new MarkPositionAdjustment(1f, 3f),
                });
            }

            asset.ReadFontAssetDefinition();
            return asset;
        }

        CoreTextGenerationSettings MakeTextCoreSettings(FontAsset fontAsset, TextSettings textSettings, bool richText = true,
            TextWrappingMode wrap = TextWrappingMode.Normal, TextOverflowMode overflow = TextOverflowMode.Overflow,
            float width = 400f, float height = 120f) =>
            new CoreTextGenerationSettings
            {
                fontAsset = fontAsset,
                textSettings = textSettings,
                screenRect = new Rect(0f, 0f, width, height),
                fontSize = 24f,
                color = new Color32(255, 255, 255, 255),
                richText = richText,
                textWrappingMode = wrap,
                overflowMode = overflow,
                textAlignment = CoreTextAlignment.TopLeft,
                parseControlCharacters = true,
            };

        static (long bytes, double ms) Measure(int iterations, Action<int> action)
        {
            for (int i = 0; i < 16; i++) action(i);
            var sw = Stopwatch.StartNew();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) action(i);
            long after = GC.GetAllocatedBytesForCurrentThread();
            sw.Stop();
            return (after - before, sw.Elapsed.TotalMilliseconds);
        }

        [Fact]
        public void LegacyTextGeneratorAndFontAndTextMesh_SteadyStateUpdatesAllocateZeroBytes()
        {
            const int iterations = 1000;
            var font = MakeBoxFont(14);
            var gen = new UnityEngine.TextGenerator();
            var plainSettings = LegacySettings(font, richText: false);
            var richSettings = LegacySettings(font, richText: true);

            var plainInputs = new string[iterations];
            var richInputs = new string[iterations];
            var quadInputs = new string[iterations];
            for (int i = 0; i < iterations; i++)
            {
                plainInputs[i] = $"Score: {1000 + i}";
                richInputs[i] = $"<color=#ff8800><b>Score:</b></color> <size=18>{1000 + i}</size> <i>+{i % 99}</i>";
                quadInputs[i] = $"<color=yellow>HP</color> <quad material=0 size=16 x=0 y=0 width=1 height=1/> {1000 + i}";
            }

            // Warm glyph atlas once with all ASCII digits/letters used below.
            font.RequestCharactersInTexture("Score: HP+0123456789", 14, FontStyle.Normal);
            font.RequestCharactersInTexture("Score:", 14, FontStyle.Bold);
            font.RequestCharactersInTexture("+0123456789", 14, FontStyle.Italic);
            font.RequestCharactersInTexture("0123456789", 18, FontStyle.Normal);

            var plain = Measure(iterations, i => Assert.True(gen.Populate(plainInputs[i], plainSettings)));
            var rich = Measure(iterations, i => Assert.True(gen.Populate(richInputs[i], richSettings)));
            var quad = Measure(iterations, i => Assert.True(gen.Populate(quadInputs[i], richSettings)));
            var requestWarm = Measure(iterations, i => font.RequestCharactersInTexture(plainInputs[i], 14, FontStyle.Normal));

            var go = Track(new GameObject("TextMeshZeroAlloc"));
            var textMesh = go.AddComponent<TextMesh>();
            textMesh.font = font;
            textMesh.fontSize = 14;
            textMesh.richText = true;
            // Fixed-length dynamic HUD updates (e.g. score counter "Score: 1000".."Score: 1999"):
            // Mesh reuses its exact vertex/color/uv/triangle backing arrays -> 0 B/call.
            var meshFixed = Measure(iterations, i =>
            {
                textMesh.text = plainInputs[i];
                if (textMesh.RenderMesh() == null) throw new InvalidOperationException("Expected mesh");
            });
            // Variable-length rich-text updates (only reallocates Mesh backing arrays on length transitions,
            // vs allocating 4 arrays + SubMesh on every update before optimization).
            var meshRich = Measure(iterations, i =>
            {
                textMesh.text = richInputs[i];
                if (textMesh.RenderMesh() == null) throw new InvalidOperationException("Expected mesh");
            });

            m_Output.WriteLine($"Legacy Plain Populate ({iterations}): {plain.bytes} B ({plain.bytes / (double)iterations:F1} B/call), {plain.ms:F2} ms");
            m_Output.WriteLine($"Legacy Rich Populate ({iterations}): {rich.bytes} B ({rich.bytes / (double)iterations:F1} B/call), {rich.ms:F2} ms");
            m_Output.WriteLine($"Legacy Quad Populate ({iterations}): {quad.bytes} B ({quad.bytes / (double)iterations:F1} B/call), {quad.ms:F2} ms");
            m_Output.WriteLine($"Font.RequestCharactersInTexture warm ({iterations}): {requestWarm.bytes} B ({requestWarm.bytes / (double)iterations:F1} B/call), {requestWarm.ms:F2} ms");
            m_Output.WriteLine($"TextMesh fixed-length update ({iterations}): {meshFixed.bytes} B ({meshFixed.bytes / (double)iterations:F1} B/call), {meshFixed.ms:F2} ms");
            m_Output.WriteLine($"TextMesh variable-rich update ({iterations}): {meshRich.bytes} B ({meshRich.bytes / (double)iterations:F1} B/call), {meshRich.ms:F2} ms");

            Assert.Equal(0L, plain.bytes);
            Assert.Equal(0L, rich.bytes);
            Assert.Equal(0L, quad.bytes);
            Assert.Equal(0L, requestWarm.bytes);
            Assert.Equal(0L, meshFixed.bytes);
            Assert.True(meshRich.bytes < 100_000L, $"Expected <100 KB across 1000 variable-length TextMesh updates, got {meshRich.bytes} B");
        }

        [Fact]
        public void TextCoreGenerateTextAndPreferredValues_SteadyStateUpdatesAllocateZeroBytes()
        {
            const int iterations = 1000;
            var fontAsset = MakeStaticTextCoreFont();
            var textSettings = Track(ScriptableObject.CreateInstance<TextSettings>());
            var gen = new CoreTextGenerator();
            var info = new CoreTextInfo();

            var plainInputs = new string[iterations];
            var richInputs = new string[iterations];
            for (int i = 0; i < iterations; i++)
            {
                plainInputs[i] = $"Score: {1000 + i}  Combo x{i % 20}";
                richInputs[i] = $"<color=#ff8800><b>Score:</b></color> <size=28>{1000 + i}</size> <i>+{i % 99}</i>";
            }

            var plainSettings = MakeTextCoreSettings(fontAsset, textSettings, richText: false);
            var richSettings = MakeTextCoreSettings(fontAsset, textSettings, richText: true);

            // Warm both plain and rich generation paths so TextInfo backing buffers reach steady-state capacity.
            for (int i = 0; i < 4; i++)
            {
                plainSettings.text = plainInputs[i];
                gen.GenerateText(plainSettings, info);
                richSettings.text = richInputs[i];
                gen.GenerateText(richSettings, info);
            }

            var plain = Measure(iterations, i =>
            {
                plainSettings.text = plainInputs[i];
                gen.GenerateText(plainSettings, info);
            });
            var rich = Measure(iterations, i =>
            {
                richSettings.text = richInputs[i];
                gen.GenerateText(richSettings, info);
            });
            var preferred = Measure(iterations, i =>
            {
                plainSettings.text = plainInputs[i];
                gen.GetPreferredValues(plainSettings, info);
            });

            m_Output.WriteLine($"TextCore Plain GenerateText ({iterations}): {plain.bytes} B ({plain.bytes / (double)iterations:F1} B/call), {plain.ms:F2} ms");
            m_Output.WriteLine($"TextCore Rich GenerateText ({iterations}): {rich.bytes} B ({rich.bytes / (double)iterations:F1} B/call), {rich.ms:F2} ms");
            m_Output.WriteLine($"TextCore GetPreferredValues ({iterations}): {preferred.bytes} B ({preferred.bytes / (double)iterations:F1} B/call), {preferred.ms:F2} ms");

            Assert.Equal(0L, plain.bytes);
            Assert.Equal(0L, rich.bytes);
            Assert.Equal(0L, preferred.bytes);
        }

        [Fact]
        public void SpriteAssetFallbackSearch_SteadyStateAllocatesZeroBytes()
        {
            var sheet = Track(new Texture2D(16, 16, TextureFormat.RGBA32, false));
            var root = Track(ScriptableObject.CreateInstance<SpriteAsset>());
            var fallback = Track(ScriptableObject.CreateInstance<SpriteAsset>());
            root.spriteSheet = sheet;
            fallback.spriteSheet = sheet;
            var glyph = new SpriteGlyph(0, new GlyphMetrics(16, 16, 0, 16, 16), new GlyphRect(0, 0, 16, 16), 1f, 0);
            fallback.spriteGlyphTable = new List<SpriteGlyph> { glyph };
            var ch = new SpriteCharacter(0x2605, glyph) { name = "star" };
            fallback.spriteCharacterTable = new List<SpriteCharacter> { ch };
            fallback.UpdateLookupTables();
            root.spriteGlyphTable = new List<SpriteGlyph>();
            root.spriteCharacterTable = new List<SpriteCharacter>();
            root.fallbackSpriteAssets = new List<SpriteAsset> { fallback };
            root.UpdateLookupTables();

            int starHash = TextUtilities.GetHashCodeCaseInSensitive("star");
            var byUnicode = Measure(200, _ =>
            {
                var found = SpriteAsset.SearchForSpriteByUnicode(root, 0x2605, true, out int idx);
                if (!ReferenceEquals(fallback, found) || idx != 0) throw new InvalidOperationException("Unexpected sprite lookup result");
            });
            var byHash = Measure(200, _ =>
            {
                var found = SpriteAsset.SearchForSpriteByHashCode(root, starHash, true, out int idx);
                if (!ReferenceEquals(fallback, found) || idx != 0) throw new InvalidOperationException("Unexpected sprite lookup result");
            });

            m_Output.WriteLine($"SpriteAsset fallback lookup (200): unicode={byUnicode.bytes} B, hash={byHash.bytes} B");
            Assert.Equal(0L, byUnicode.bytes);
            Assert.Equal(0L, byHash.bytes);
        }

        [Fact]
        public void LegacyRichTextSpanParser_PreservesColorsQuadsNestingMalformedTagsAndSurrogates()
        {
            var font = MakeBoxFont(10);
            var gen = new UnityEngine.TextGenerator();
            var settings = LegacySettings(font, richText: true, size: 10);

            // Named colors (case-insensitive) + hex #rrggbb + hex #rrggbbaa + quoted values + nested size/style.
            const string colored = "<color=YELLOW>A</color><color=\"#112233\">B</color><color='#44556680'>C</color><size='20'>D</size>";
            Assert.True(gen.Populate(colored, settings));
            Assert.Equal(4 * 4, gen.verts.Count);
            Assert.Equal(new Color32(255, 255, 0, 255), gen.verts[0].color);
            Assert.Equal(new Color32(0x11, 0x22, 0x33, 255), gen.verts[4].color);
            Assert.Equal(new Color32(0x44, 0x55, 0x66, 0x80), gen.verts[8].color);
            // 'D' at size=20 has double advance of size=10 (10 vs 5).
            Assert.Equal(10f, gen.characters[colored.IndexOf('D')].charWidth, 3);

            // <quad> with duplicate attributes (last wins) and quoted attribute values.
            Assert.True(gen.Populate("<quad size=10 size=\"20\" x=0.25 y=0.5 width=0.5 height=0.25/>", settings));
            Assert.Equal(4, gen.verts.Count);
            Assert.Equal(20f, gen.characters[0].charWidth, 3);
            Assert.Equal(new Vector2(0.25f, 0.75f), (Vector2)gen.verts[0].uv0);
            Assert.Equal(new Vector2(0.75f, 0.5f), (Vector2)gen.verts[2].uv0);

            // Malformed/unclosed tags stay literal; properly nested tags apply; mismatched closing tags leave outer tag literal.
            Assert.True(gen.Populate("<b><i>Y</i></b>Z", settings));
            Assert.Equal(2 * 4, gen.verts.Count);
            Assert.True(gen.Populate("<color=nope>X</color><b><i>Y</b>Z</i>", settings));
            Assert.Equal("<color=nope>X</color><b>Y</b>Z".Length * 4, gen.verts.Count);

            // richText=false bypasses tag parsing completely.
            var plainSettings = LegacySettings(font, richText: false, size: 10);
            Assert.True(gen.Populate("<b>A</b>", plainSettings));
            Assert.Equal("<b>A</b>".Length * 4, gen.verts.Count);

            // Surrogate pair produces one visual quad (not split into two broken chars).
            Assert.True(gen.Populate("\uD83D\uDE00", plainSettings));
            Assert.Equal(4, gen.verts.Count);

            // Empty string clears buffers cleanly.
            Assert.True(gen.Populate("", settings));
            Assert.Equal(0, gen.characterCountVisible);
            Assert.Empty(gen.verts);

            // Clearing static scratch caches does not break subsequent parses.
            NativeGlyphSource.ClearCache();
            Assert.True(gen.Populate("<color=cyan>OK</color>", settings));
            Assert.Equal(2 * 4, gen.verts.Count);
            Assert.Equal(new Color32(0, 255, 255, 255), gen.verts[0].color);
        }

        [Fact]
        public void FontAtlasAndFontEngineReset_ReusePixelBuffersAndClearStalePixels()
        {
            // FontAtlas same-size rebuild reuses Texture.m_Pixels and zeroes stale glyphs from previous frames.
            int savedFrame = Time.s_FrameCount;
            int rebuilds = 0;
            Font font = MakeBoxFont(16);
            Action<Font> onRebuild = f => { if (ReferenceEquals(f, font)) rebuilds++; };
            Font.textureRebuilt += onRebuild;
            try
            {
                Time.s_FrameCount = 100;
                // Font size 16 -> 128x128 blocks (4 blocks in the initial 256x256 atlas).
                // Size 110 in BoxGlyphSource gives 55x77 ink (+2 padding = 57x79 cell): 2 cells per 128x128
                // block, so 8 wide glyphs ("ABCDEFGH") fill all 4 blocks of the initial 256x256 atlas cleanly.
                font.RequestCharactersInTexture("ABCDEFGH", 110, FontStyle.Normal);
                var atlas = font.Atlas;
                int w = atlas.Texture.width, h = atlas.Texture.height;
                Assert.Equal((256, 256), (w, h));
                var firstPixels = atlas.Texture.m_Pixels;
                Assert.NotNull(firstPixels);
                int inkBefore = 0;
                for (int i = 0; i < firstPixels.Length; i++)
                    if (firstPixels[i].a != 0) inkBefore++;
                Assert.Equal(8 * 55 * 77, inkBefore);
                int rebuildsBefore = rebuilds;

                // Next frame: requesting a 9th 110px glyph overflows the 256x256 atlas, evicting frame 100's
                // 8 glyphs and rebuilding at the exact same 256x256 size via FontAtlas.Reset().
                Time.s_FrameCount = 101;
                font.RequestCharactersInTexture("J", 110, FontStyle.Normal);

                Assert.True(rebuilds > rebuildsBefore, "Expected FontAtlas same-size rebuild to fire");
                Assert.Equal((w, h), (atlas.Texture.width, atlas.Texture.height));
                Assert.Same(firstPixels, atlas.Texture.m_Pixels);

                int inkAfter = 0;
                for (int i = 0; i < firstPixels.Length; i++)
                    if (firstPixels[i].a != 0) inkAfter++;
                // Only 'J' (55x77 = 4235 px) may remain; stale frame-100 ink (33880 px) must have been cleared.
                Assert.Equal(55 * 77, inkAfter);
            }
            finally
            {
                Font.textureRebuilt -= onRebuild;
                Time.s_FrameCount = savedFrame;
            }

            // FontEngine.ResetAtlasTexture reuses m_Pixels for both Alpha8 and RGBA32 and clears stale ink.
            var alphaTex = Track(new Texture2D(32, 32, TextureFormat.Alpha8, false));
            FontEngine.ResetAtlasTexture(alphaTex);
            var alphaBuf = alphaTex.m_Pixels;
            alphaBuf[0] = new Color32(10, 20, 30, 200);
            FontEngine.ResetAtlasTexture(alphaTex);
            Assert.Same(alphaBuf, alphaTex.m_Pixels);
            Assert.Equal(new Color32(255, 255, 255, 0), alphaTex.m_Pixels[0]);

            var rgbaTex = Track(new Texture2D(32, 32, TextureFormat.RGBA32, false));
            FontEngine.ResetAtlasTexture(rgbaTex);
            var rgbaBuf = rgbaTex.m_Pixels;
            rgbaBuf[0] = new Color32(10, 20, 30, 200);
            FontEngine.ResetAtlasTexture(rgbaTex);
            Assert.Same(rgbaBuf, rgbaTex.m_Pixels);
            Assert.Equal(new Color32(0, 0, 0, 0), rgbaTex.m_Pixels[0]);
        }

        sealed class ErrorCaptureHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Errors = new List<string>();
            internal ErrorCaptureHandler(ILogHandler inner) => m_Inner = inner;
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
            {
                if (logType == LogType.Error || logType == LogType.Assert || logType == LogType.Exception)
                    Errors.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
                m_Inner.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, UnityEngine.Object context)
            {
                Errors.Add(exception.ToString());
                m_Inner.LogException(exception, context);
            }
        }

        [Fact]
        public void TextMeshSubmeshReuse_PreservesGeometryBoundsAndLogsZeroErrorsAcrossGrowShrinkSteadyAndEmpty()
        {
            var logger = UnityEngine.Debug.unityLogger;
            var prevHandler = logger.logHandler;
            var capture = new ErrorCaptureHandler(prevHandler);
            logger.logHandler = capture;
            try
            {
                var font = MakeBoxFont(10);
                var go = Track(new GameObject("TextMeshTransitions"));
                var tm = go.AddComponent<TextMesh>();
                tm.font = font;
                tm.fontSize = 10;
                tm.characterSize = 10f;

                // 1. Initial 4-char mesh ("ABCD"): 4 quads = 16 verts, 24 indices.
                tm.text = "ABCD";
                var mesh = tm.RenderMesh();
                Assert.NotNull(mesh);
                Assert.Equal(16, mesh.vertexCount);
                Assert.Equal(24, mesh.triangles.Length);
                float width4 = mesh.bounds.size.x;
                Assert.Equal(20f, width4, 3);

                // 2. Shrink ("A"): must set triangles before vertices -> no LogError, 4 verts, 6 indices, updated bounds.
                tm.text = "A";
                Assert.Same(mesh, tm.RenderMesh());
                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(6, mesh.triangles.Length);
                Assert.Equal(5f, mesh.bounds.size.x, 3);

                // 3. Steady same-count update ("Z"): 4 verts, 6 indices.
                tm.text = "Z";
                Assert.Same(mesh, tm.RenderMesh());
                Assert.Equal(4, mesh.vertexCount);
                Assert.Equal(6, mesh.triangles.Length);
                Assert.Equal(5f, mesh.bounds.size.x, 3);

                // 4. Empty text (""): clears mesh cleanly to 0 verts, 0 indices, zero width (single-line height).
                tm.text = "";
                Assert.Same(mesh, tm.RenderMesh());
                Assert.Equal(0, mesh.vertexCount);
                Assert.Empty(mesh.triangles);
                Assert.Equal(0f, mesh.bounds.size.x, 3);
                Assert.Equal(10f, mesh.bounds.size.y, 3);
                Assert.Equal(0f, mesh.bounds.size.z, 3);

                // 5. Regrow from empty ("XY"): 8 verts, 12 indices, restored bounds.
                tm.text = "XY";
                Assert.Same(mesh, tm.RenderMesh());
                Assert.Equal(8, mesh.vertexCount);
                Assert.Equal(12, mesh.triangles.Length);
                Assert.Equal(10f, mesh.bounds.size.x, 3);

                Assert.Empty(capture.Errors);
            }
            finally
            {
                logger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void TextCoreGammaToLinearLut_MatchesPowFormulaBitForBitForAll256Values()
        {
            static byte ReferenceGammaToLinear(byte value)
            {
                float v = value / 255f;
                if (v <= 0.04045f) return (byte)(v / 12.92f * 255f);
                if (v < 1f) return (byte)(Mathf.Pow((v + 0.055f) / 1.055f, 2.4f) * 255f);
                if (v == 1f) return 255;
                return (byte)(Mathf.Pow(v, 2.2f) * 255f);
            }

            for (int i = 0; i < 256; i++)
            {
                byte v = (byte)i;
                byte alpha = (byte)(255 - i);
                byte expected = ReferenceGammaToLinear(v);
                Color32 actual = TextGeneratorUtilities.GammaToLinear(new Color32(v, v, v, alpha));
                Assert.Equal(expected, actual.r);
                Assert.Equal(expected, actual.g);
                Assert.Equal(expected, actual.b);
                Assert.Equal(alpha, actual.a);
            }
        }

        [Fact]
        public void TextCoreLazyMarkOccurrences_AppliesMarkToMarkAcrossWrapsAndClearsOnPlainText()
        {
            var fontWithMarks = MakeStaticTextCoreFont(includeMarks: true);
            var fontWithoutMarks = MakeStaticTextCoreFont(includeMarks: false);
            var textSettings = Track(ScriptableObject.CreateInstance<TextSettings>());
            var gen = new CoreTextGenerator();
            var infoWith = new CoreTextInfo();
            var infoWithout = new CoreTextInfo();

            bool addedMark = !CoreTextGenerationSettings.fontFeatures.Contains(OTL_FeatureTag.mark);
            bool addedMkmk = !CoreTextGenerationSettings.fontFeatures.Contains(OTL_FeatureTag.mkmk);
            if (addedMark) CoreTextGenerationSettings.fontFeatures.Add(OTL_FeatureTag.mark);
            if (addedMkmk) CoreTextGenerationSettings.fontFeatures.Add(OTL_FeatureTag.mkmk);
            try
            {
                // Narrow width forces a word-wrap rewind onto line 2 for the second mark chain.
                string markedText = "A\u0301\u0302 A\u0301\u0302";
                var settingsWith = MakeTextCoreSettings(fontWithMarks, textSettings, richText: false, wrap: TextWrappingMode.Normal, width: 32f, height: 200f);
                settingsWith.text = markedText;
                var settingsWithout = MakeTextCoreSettings(fontWithoutMarks, textSettings, richText: false, wrap: TextWrappingMode.Normal, width: 32f, height: 200f);
                settingsWithout.text = markedText;

                gen.GenerateText(settingsWith, infoWith);
                gen.GenerateText(settingsWithout, infoWithout);

                Assert.Equal(2, infoWith.lineCount);
                Assert.Equal(2, infoWithout.lineCount);
                // Measure mark 2 relative to its base 'A' (index 2 vs 0 on line 1; index 6 vs 4 on wrapped line 2):
                // MarkToBase (+22 units) + MarkToMark (+11 units) at scale 0.75 raises mark 2 by +24.75 px above 'A'.
                float line1LiftWith = infoWith.textElementInfo[2].baseLine - infoWith.textElementInfo[0].baseLine;
                float line1LiftWithout = infoWithout.textElementInfo[2].baseLine - infoWithout.textElementInfo[0].baseLine;
                float line2LiftWith = infoWith.textElementInfo[6].baseLine - infoWith.textElementInfo[4].baseLine;
                float line2LiftWithout = infoWithout.textElementInfo[6].baseLine - infoWithout.textElementInfo[4].baseLine;
                Assert.Equal(0f, line1LiftWithout, 3);
                Assert.Equal(0f, line2LiftWithout, 3);
                Assert.Equal(24.75f, line1LiftWith, 3);
                Assert.Equal(24.75f, line2LiftWith, 3);

                // Preferred measurement also triggers lazy mark occurrences and reflects the raised mark height.
                Vector2 prefWith = gen.GetPreferredValues(settingsWith, infoWith);
                Vector2 prefWithout = gen.GetPreferredValues(settingsWithout, infoWithout);
                Assert.True(prefWith.y > prefWithout.y);

                // Subsequent plain text on the same generator must not leak any mark state.
                settingsWith.screenRect = new Rect(0f, 0f, 400f, 200f);
                settingsWith.text = "Hello";
                gen.GenerateText(settingsWith, infoWith);
                Assert.Equal(5, infoWith.characterCount);
                Assert.Equal(1, infoWith.lineCount);
            }
            finally
            {
                if (addedMkmk) CoreTextGenerationSettings.fontFeatures.Remove(OTL_FeatureTag.mkmk);
                if (addedMark) CoreTextGenerationSettings.fontFeatures.Remove(OTL_FeatureTag.mark);
            }
        }

        [Fact]
        public void TextCoreLayoutStateGating_PreservesTruncateLinkedEllipsisAndNoWrapSemantics()
        {
            var fontAsset = MakeStaticTextCoreFont();
            var textSettings = Track(ScriptableObject.CreateInstance<TextSettings>());
            var gen = new CoreTextGenerator();
            var info = new CoreTextInfo();

            // Control 1: Truncate with vertical overflow (restores m_SavedLastValidState).
            var truncateSettings = MakeTextCoreSettings(fontAsset, textSettings, richText: false, wrap: TextWrappingMode.Normal, overflow: TextOverflowMode.Truncate, width: 90f, height: 30f);
            truncateSettings.text = "Alpha Beta Gamma Delta";
            gen.GenerateText(truncateSettings, info);
            Assert.True(info.characterCount < truncateSettings.text.Length);
            Assert.Equal(1, info.lineCount);

            // Control 2: NoWrap + Truncate (restores m_SavedWordWrapState when width overflows).
            var noWrapTruncate = MakeTextCoreSettings(fontAsset, textSettings, richText: false, wrap: TextWrappingMode.NoWrap, overflow: TextOverflowMode.Truncate, width: 70f, height: 100f);
            noWrapTruncate.text = "ABCDEFGHIJ";
            gen.GenerateText(noWrapTruncate, info);
            Assert.True(info.characterCount < "ABCDEFGHIJ".Length);
            Assert.Equal(1, info.lineCount);

            // Control 3: Linked with explicit newline overflowing height (restores m_SavedLastValidState).
            var linkedSettings = MakeTextCoreSettings(fontAsset, textSettings, richText: false, wrap: TextWrappingMode.Normal, overflow: TextOverflowMode.Linked, width: 200f, height: 30f);
            linkedSettings.text = "LineOne\nLineTwo\nLineThree";
            gen.GenerateText(linkedSettings, info);
            Assert.True(info.characterCount < linkedSettings.text.Length);
            Assert.True(info.lineCount < 3);

            // Control 4: Ellipsis across multi-line text with a size change on line 2 (exercises m_SavedEllipsisState ascender adjustment).
            var ellipsisSettings = MakeTextCoreSettings(fontAsset, textSettings, richText: true, wrap: TextWrappingMode.Normal, overflow: TextOverflowMode.Ellipsis, width: 110f, height: 75f);
            ellipsisSettings.text = "First\n<size=30>Second</size> Third Fourth Fifth";
            gen.GenerateText(ellipsisSettings, info);
            bool hasEllipsis = false;
            for (int i = 0; i < info.characterCount; i++)
                if (info.textElementInfo[i].character == 0x2026) { hasEllipsis = true; break; }
            Assert.True(hasEllipsis);
        }

        [Fact]
        public void FontAssetSortTables_ZeroAllocWhenAlreadySortedAndStableWhenUnsorted()
        {
            var asset = MakeStaticTextCoreFont();
            var charsBefore = asset.characterTable;
            var glyphsBefore = asset.glyphTable;

            // Already sorted: must not allocate or replace the backing lists.
            var sortedMeasure = Measure(100, _ => asset.SortAllTables());
            Assert.Same(charsBefore, asset.characterTable);
            Assert.Same(glyphsBefore, asset.glyphTable);
            Assert.Equal(0L, sortedMeasure.bytes);

            // Unsorted: must sort ascending by unicode / glyph index.
            (asset.characterTable[0], asset.characterTable[1]) = (asset.characterTable[1], asset.characterTable[0]);
            (asset.glyphTable[0], asset.glyphTable[1]) = (asset.glyphTable[1], asset.glyphTable[0]);
            asset.SortAllTables();
            Assert.True(asset.characterTable[0].unicode < asset.characterTable[1].unicode);
            Assert.True(asset.glyphTable[0].index < asset.glyphTable[1].index);
        }
    }
}
