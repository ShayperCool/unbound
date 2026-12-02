using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.Text;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class TextCoreSpriteAssetTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Logs = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Logs.Add((logType, string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Logs.Add((LogType.Exception, exception.ToString()));
        }

        [Fact]
        public void SpriteAssetDefaultsLookupFallbackSearchAndSortingMatchUnity()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var asset = ScriptableObject.CreateInstance<SpriteAsset>();
            var fallback = ScriptableObject.CreateInstance<SpriteAsset>();
            var defaultAsset = ScriptableObject.CreateInstance<SpriteAsset>();
            var settingsFallback = ScriptableObject.CreateInstance<SpriteAsset>();
            var settings = ScriptableObject.CreateInstance<TextSettings>();
            var tex = new Texture2D(64, 32);
            try
            {
                // Fresh SpriteAsset has null spriteSheet -> UpdateLookupTables throws NullReferenceException on table reads.
                Assert.Null(asset.spriteSheet);
                Assert.Empty(asset.spriteGlyphTable);
                Assert.Throws<NullReferenceException>(() => _ = asset.spriteCharacterTable);
                Assert.Throws<NullReferenceException>(() => _ = asset.spriteCharacterLookupTable);

                // SpriteCharacter & SpriteGlyph constructors populate TextElementType.Sprite, scale, and fields.
                var bareChar = new SpriteCharacter();
                Assert.Equal(TextElementType.Sprite, bareChar.elementType);
                Assert.Equal(0f, bareChar.scale);
                Assert.Null(bareChar.name);

                var g2 = new SpriteGlyph(2, new GlyphMetrics(10, 10, 0, 10, 12), new GlyphRect(0, 0, 10, 10), 1f, 0);
                var g1a = new SpriteGlyph(1, new GlyphMetrics(8, 8, 0, 8, 9), new GlyphRect(10, 0, 8, 8), 1.5f, 0, null);
                var g1b = new SpriteGlyph(1, new GlyphMetrics(6, 6, 0, 6, 7), new GlyphRect(18, 0, 6, 6), 2.5f, 0, null);
                // Add characters intentionally out of unicode order, with duplicate unicode, duplicate name, unlinked glyph/textAsset,
                // unmapped glyphIndex, and null entries to verify UpdateLookupTables linking/skipping/first-wins and sorting stability.
                var cHeart = new SpriteCharacter(0x2764, asset, g1a) { name = "Heart" };
                var cStarA = new SpriteCharacter { unicode = 0x2605, glyphIndex = 2, name = "Star" }; // glyph & textAsset unlinked
                var cStarB = new SpriteCharacter(0x2605, g1a) { name = "STAR" }; // duplicate unicode & case-insensitive name
                var cNoUnicode = new SpriteCharacter(0xFFFE, asset, g1a) { name = "NoCode" };
                var cUnmappedGlyph = new SpriteCharacter { unicode = 0x2600, glyphIndex = 999, name = "Sun" };
                Assert.Equal(TextElementType.Sprite, cStarB.elementType);
                Assert.Equal(1u, cStarB.glyphIndex);
                Assert.Equal(1f, cStarB.scale);
                Assert.Same(asset, cHeart.textAsset);
                Assert.Null(cStarA.glyph);
                Assert.Null(cStarA.textAsset);

                asset.spriteSheet = tex;
                Assert.Equal(64f, asset.width);
                Assert.Equal(32f, asset.height);
                asset.spriteGlyphTable.Add(g2);
                asset.spriteGlyphTable.Add(g1a);
                asset.spriteGlyphTable.Add(g1b); // duplicate glyph index 1 -> first-wins (g1a)
                asset.spriteCharacterTable.Add(null);
                asset.spriteCharacterTable.Add(cHeart);
                asset.spriteCharacterTable.Add(cStarA);
                asset.spriteCharacterTable.Add(cStarB);
                asset.spriteCharacterTable.Add(cNoUnicode);
                asset.spriteCharacterTable.Add(cUnmappedGlyph);
                asset.UpdateLookupTables();

                // UpdateLookupTables links unlinked glyph & textAsset, preserves first-wins on duplicate glyphIndex/unicode/name,
                // skips null and unmapped-glyphIndex entries, and excludes 0xFFFE from unicode lookup.
                Assert.Same(g2, cStarA.glyph);
                Assert.Same(asset, cStarA.textAsset);
                Assert.Same(g1a, cStarB.glyph);
                Assert.Same(asset, cStarB.textAsset);
                Assert.Null(cUnmappedGlyph.glyph);
                Assert.Null(cUnmappedGlyph.textAsset);
                Assert.Equal(6, asset.spriteCharacterTable.Count);
                Assert.Equal(2, asset.spriteCharacterLookupTable.Count); // 0x2764, 0x2605 (first-wins cStarA); 0xFFFE & unmapped 0x2600 excluded
                Assert.Same(cStarA, asset.spriteCharacterLookupTable[0x2605]);
                Assert.Equal(1, asset.GetSpriteIndexFromName("heart")); // index 1 (0 is null)
                Assert.Equal(2, asset.GetSpriteIndexFromName("star")); // first-wins cStarA at index 2
                Assert.Equal(2, asset.GetSpriteIndexFromUnicode(0x2605)); // cStarA.glyphIndex == 2 (first-wins)
                Assert.Equal(-1, asset.GetSpriteIndexFromUnicode(0x2600)); // unmapped glyphIndex skipped
                Assert.Equal(-1, asset.GetSpriteIndexFromUnicode(0xFFFE));
                Assert.Equal(-1, asset.GetSpriteIndexFromName("Missing"));

                // JsonUtility deserialization round-trip + UpdateLookupTables re-linking.
                var roundTrip = ScriptableObject.CreateInstance<SpriteAsset>();
                try
                {
                    roundTrip.spriteSheet = tex;
                    JsonUtility.FromJsonOverwrite(
                        "{\"m_SpriteGlyphTable\":[{\"m_Index\":5,\"m_Scale\":1.0,\"m_AtlasIndex\":0}],\"m_SpriteCharacterTable\":[{\"m_Unicode\":9731,\"m_GlyphIndex\":5,\"m_Name\":\"Snowman\",\"m_Scale\":1.0}]}",
                        roundTrip);
                    roundTrip.UpdateLookupTables();
                    Assert.Single(roundTrip.spriteCharacterTable);
                    Assert.Same(roundTrip.spriteGlyphTable[0], roundTrip.spriteCharacterTable[0].glyph);
                    Assert.Same(roundTrip, roundTrip.spriteCharacterTable[0].textAsset);
                    Assert.Equal(5, roundTrip.GetSpriteIndexFromUnicode(9731));
                    Assert.Equal(0, roundTrip.GetSpriteIndexFromName("snowman"));
                }
                finally
                {
                    Object.DestroyImmediate(roundTrip);
                }

                // Fallback search with cycle protection, TextSettings.defaultSpriteAsset, TextSettings.fallbackSpriteAssets,
                // and missingSpriteCharacterUnicode fallback.
                fallback.spriteSheet = tex;
                var fg = new SpriteGlyph(7, default, default, 1f, 0);
                var fc = new SpriteCharacter(0x1F600, fg) { name = "Smile" };
                fallback.spriteGlyphTable.Add(fg);
                fallback.spriteCharacterTable.Add(fc);
                fallback.UpdateLookupTables();

                defaultAsset.spriteSheet = tex;
                var dg = new SpriteGlyph(11, default, default, 1f, 0);
                var dc = new SpriteCharacter(0x2615, dg) { name = "Coffee" };
                var dMissing = new SpriteCharacter(0xFFFD, dg) { name = "DefaultMissing" };
                defaultAsset.spriteGlyphTable.Add(dg);
                defaultAsset.spriteCharacterTable.Add(dc);
                defaultAsset.spriteCharacterTable.Add(dMissing);
                defaultAsset.UpdateLookupTables();

                settingsFallback.spriteSheet = tex;
                var sfg = new SpriteGlyph(13, default, default, 1f, 0);
                var sfc = new SpriteCharacter(0x26A1, sfg) { name = "Bolt" };
                settingsFallback.spriteGlyphTable.Add(sfg);
                settingsFallback.spriteCharacterTable.Add(sfc);
                settingsFallback.UpdateLookupTables();

                asset.fallbackSpriteAssets = new List<SpriteAsset> { asset, fallback };
                fallback.fallbackSpriteAssets = new List<SpriteAsset> { asset }; // cycle

                var foundUnicode = SpriteAsset.SearchForSpriteByUnicode(asset, 0x1F600, true, out int uIdx);
                Assert.Same(fallback, foundUnicode);
                Assert.Equal(7, uIdx);
                Assert.Null(SpriteAsset.SearchForSpriteByUnicode(asset, 0x1F600, false, out int uIdxNoFb));
                Assert.Equal(-1, uIdxNoFb);

                int smileHash = TextUtilities.GetHashCodeCaseInSensitive("smile");
                var foundHash = SpriteAsset.SearchForSpriteByHashCode(asset, smileHash, true, out int hIdx);
                Assert.Same(fallback, foundHash);
                Assert.Equal(0, hIdx);

                // SearchForSpriteByHashCode falls back to TextSettings.defaultSpriteAsset (and its fallbacks) and its missingSpriteCharacterUnicode.
                defaultAsset.fallbackSpriteAssets = new List<SpriteAsset> { settingsFallback };
                settings.defaultSpriteAsset = defaultAsset;
                settings.missingSpriteCharacterUnicode = 0xFFFD;

                int coffeeHash = TextUtilities.GetHashCodeCaseInSensitive("coffee");
                var foundInDefault = SpriteAsset.SearchForSpriteByHashCode(asset, coffeeHash, true, out int dIdx, settings);
                Assert.Same(defaultAsset, foundInDefault);
                Assert.Equal(0, dIdx);

                int boltHash = TextUtilities.GetHashCodeCaseInSensitive("bolt");
                var foundInSettingsFb = SpriteAsset.SearchForSpriteByHashCode(asset, boltHash, true, out int sfIdx, settings);
                Assert.Same(settingsFallback, foundInSettingsFb);
                Assert.Equal(0, sfIdx);

                int unknownHash = TextUtilities.GetHashCodeCaseInSensitive("does-not-exist");
                var foundMissingInDefault = SpriteAsset.SearchForSpriteByHashCode(asset, unknownHash, true, out int mIdx, settings);
                Assert.Same(defaultAsset, foundMissingInDefault);
                Assert.Equal(11, mIdx);

                // Remove null character entry before sorting, then verify unsorted input reordering, duplicate-key stability,
                // new List<T> replacement (non-aliasing), and single-null element NRE matching Unity's OrderBy().ToList().
                asset.spriteCharacterTable.RemoveAt(0);
                var glyphsBefore = asset.spriteGlyphTable;
                var charsBefore = asset.spriteCharacterTable;
                Assert.Equal(2u, glyphsBefore[0].index);
                Assert.Equal(0x2764u, charsBefore[0].unicode);

                asset.SortGlyphAndCharacterTables();

                Assert.NotSame(glyphsBefore, asset.spriteGlyphTable);
                Assert.NotSame(charsBefore, asset.spriteCharacterTable);
                // Original captured lists remain unmutated.
                Assert.Equal(2u, glyphsBefore[0].index);
                Assert.Equal(0x2764u, charsBefore[0].unicode);

                // Glyphs sorted ascending by index with stable tie order (g1a before g1b).
                Assert.Equal(new[] { 1u, 1u, 2u }, new[] { asset.spriteGlyphTable[0].index, asset.spriteGlyphTable[1].index, asset.spriteGlyphTable[2].index });
                Assert.Same(g1a, asset.spriteGlyphTable[0]);
                Assert.Same(g1b, asset.spriteGlyphTable[1]);
                Assert.Same(g2, asset.spriteGlyphTable[2]);

                // Characters sorted ascending by unicode (0x2600 < 0x2605 == 0x2605 < 0x2764 < 0xFFFE) with stable tie order (cStarA before cStarB).
                Assert.Same(cUnmappedGlyph, asset.spriteCharacterTable[0]);
                Assert.Same(cStarA, asset.spriteCharacterTable[1]);
                Assert.Same(cStarB, asset.spriteCharacterTable[2]);
                Assert.Same(cHeart, asset.spriteCharacterTable[3]);
                Assert.Same(cNoUnicode, asset.spriteCharacterTable[4]);

                // Single null element throws NullReferenceException (matching LINQ OrderBy key evaluation on index 0).
                var singleNull = ScriptableObject.CreateInstance<SpriteAsset>();
                try
                {
                    singleNull.spriteSheet = tex;
                    singleNull.spriteGlyphTable = new List<SpriteGlyph> { null };
                    Assert.Throws<NullReferenceException>(() => singleNull.SortGlyphTable());
                    singleNull.spriteCharacterTable = new List<SpriteCharacter> { null };
                    Assert.Throws<NullReferenceException>(() => singleNull.SortCharacterTable());
                }
                finally
                {
                    Object.DestroyImmediate(singleNull);
                }
            }
            finally
            {
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(settingsFallback);
                Object.DestroyImmediate(defaultAsset);
                Object.DestroyImmediate(fallback);
                Object.DestroyImmediate(asset);
            }
        }

        [Fact]
        public void UnmeasuredReleaseEmitsStubNoticesForSpriteAssetTypes()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            string[] expectedNotices =
            {
                "UnityEngine.TextCore.Text.SpriteCharacter.ctor",
                "UnityEngine.TextCore.Text.SpriteCharacter.name",
                "UnityEngine.TextCore.Text.SpriteGlyph.ctor",
                "UnityEngine.TextCore.Text.SpriteAsset.faceInfo",
                "UnityEngine.TextCore.Text.SpriteAsset.spriteSheet",
                "UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterTable",
                "UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterLookupTable",
                "UnityEngine.TextCore.Text.SpriteAsset.spriteGlyphTable",
                "UnityEngine.TextCore.Text.SpriteAsset.UpdateLookupTables",
                "UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromHashcode",
                "UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromUnicode",
                "UnityEngine.TextCore.Text.SpriteAsset.GetSpriteIndexFromName",
                "UnityEngine.TextCore.Text.SpriteAsset.SearchForSpriteByUnicode",
                "UnityEngine.TextCore.Text.SpriteAsset.SearchForSpriteByHashCode",
                "UnityEngine.TextCore.Text.SpriteAsset.SortGlyphTable",
                "UnityEngine.TextCore.Text.SpriteAsset.SortCharacterTable",
                "UnityEngine.TextCore.Text.SpriteAsset.SortGlyphAndCharacterTables",
            };
            foreach (var key in expectedNotices)
                Unbound.Runtime.Stubs.Forget(key);

            var asset = ScriptableObject.CreateInstance<SpriteAsset>();
            try
            {
                var ch = new SpriteCharacter();
                Assert.Equal((TextElementType)0, ch.elementType);
                Assert.Null(ch.name);
                var g = new SpriteGlyph();
                var ch2 = new SpriteCharacter(0x41, g);
                Assert.Equal((TextElementType)0, ch2.elementType);
                var ch3 = new SpriteCharacter(0x41, asset, g);
                Assert.Equal((TextElementType)0, ch3.elementType);
                var g2 = new SpriteGlyph(1, default, default, 2f, 0);
                Assert.Equal(0u, g2.index);
                var g3 = new SpriteGlyph(1, default, default, 2f, 0, null);
                Assert.Equal(0u, g3.index);

                Assert.Equal(default, asset.faceInfo);
                Assert.Null(asset.spriteSheet);
                Assert.Empty(asset.spriteCharacterTable);
                Assert.Empty(asset.spriteCharacterLookupTable);
                Assert.Empty(asset.spriteGlyphTable);
                Assert.Null(asset.fallbackSpriteAssets);
                asset.UpdateLookupTables();
                Assert.Equal(0, asset.GetSpriteIndexFromHashcode(123));
                Assert.Equal(0, asset.GetSpriteIndexFromUnicode(0x41));
                Assert.Equal(0, asset.GetSpriteIndexFromName("a"));
                Assert.Null(SpriteAsset.SearchForSpriteByUnicode(asset, 0x41, true, out int uIdx));
                Assert.Equal(0, uIdx);
                Assert.Null(SpriteAsset.SearchForSpriteByHashCode(asset, 123, true, out int hIdx));
                Assert.Equal(0, hIdx);
                asset.SortGlyphTable();
                asset.SortCharacterTable();
                asset.SortGlyphAndCharacterTables();

                foreach (var key in expectedNotices)
                    Assert.Contains(capture.Logs, e => e.Message.Contains(key, StringComparison.Ordinal));
            }
            finally
            {
                Object.DestroyImmediate(asset);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
