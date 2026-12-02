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
                var g1 = new SpriteGlyph(1, new GlyphMetrics(8, 8, 0, 8, 9), new GlyphRect(10, 0, 8, 8), 1.5f, 0, null);
                var c2 = new SpriteCharacter(0x2605, g2) { name = "Star" };
                var c1 = new SpriteCharacter(0x2764, asset, g1) { name = "Heart" };
                var cNoUnicode = new SpriteCharacter(0xFFFE, asset, g1) { name = "NoCode" };
                Assert.Equal(TextElementType.Sprite, c2.elementType);
                Assert.Equal(2u, c2.glyphIndex);
                Assert.Equal(1f, c2.scale);
                Assert.Same(asset, c1.textAsset);

                asset.spriteSheet = tex;
                Assert.Equal(64f, asset.width);
                Assert.Equal(32f, asset.height);
                asset.spriteGlyphTable.Add(g2);
                asset.spriteGlyphTable.Add(g1);
                asset.spriteCharacterTable.Add(c2);
                asset.spriteCharacterTable.Add(c1);
                asset.spriteCharacterTable.Add(cNoUnicode);
                asset.UpdateLookupTables();

                Assert.Equal(3, asset.spriteCharacterTable.Count);
                Assert.Equal(2, asset.spriteCharacterLookupTable.Count); // 0xFFFE excluded
                Assert.Same(c2, asset.spriteCharacterLookupTable[0x2605]);
                Assert.Equal(0, asset.GetSpriteIndexFromName("star")); // case-insensitive
                Assert.Equal(1, asset.GetSpriteIndexFromName("HEART"));
                Assert.Equal(2, asset.GetSpriteIndexFromUnicode(0x2605)); // returns glyphIndex
                Assert.Equal(-1, asset.GetSpriteIndexFromUnicode(0xFFFE));
                Assert.Equal(-1, asset.GetSpriteIndexFromName("Missing"));

                // Fallback search with cycle protection and TextSettings missingSpriteCharacterUnicode fallback.
                fallback.spriteSheet = tex;
                var fg = new SpriteGlyph(7, default, default, 1f, 0);
                var fc = new SpriteCharacter(0x1F600, fg) { name = "Smile" };
                var missingChar = new SpriteCharacter(0xFFFD, fg) { name = "MissingGlyph" };
                fallback.spriteGlyphTable.Add(fg);
                fallback.spriteCharacterTable.Add(fc);
                fallback.spriteCharacterTable.Add(missingChar);
                fallback.UpdateLookupTables();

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

                settings.missingSpriteCharacterUnicode = 0xFFFD;
                int unknownHash = TextUtilities.GetHashCodeCaseInSensitive("does-not-exist");
                var foundMissing = SpriteAsset.SearchForSpriteByHashCode(asset, unknownHash, true, out int mIdx, settings);
                Assert.Same(fallback, foundMissing);
                Assert.Equal(7, mIdx);

                // SortGlyphAndCharacterTables orders glyphs by index and characters by unicode stably.
                asset.SortGlyphAndCharacterTables();
                Assert.Equal(1u, asset.spriteGlyphTable[0].index);
                Assert.Equal(2u, asset.spriteGlyphTable[1].index);
                Assert.Equal(0x2605u, asset.spriteCharacterTable[0].unicode);
                Assert.Equal(0x2764u, asset.spriteCharacterTable[1].unicode);
                Assert.Equal(0xFFFEu, asset.spriteCharacterTable[2].unicode);
            }
            finally
            {
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(settings);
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
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteCharacter.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteCharacter.name");
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteGlyph.ctor");
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterTable");
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterLookupTable");
            Unbound.Runtime.Stubs.Forget("UnityEngine.TextCore.Text.SpriteAsset.UpdateLookupTables");

            var asset = ScriptableObject.CreateInstance<SpriteAsset>();
            try
            {
                var ch = new SpriteCharacter();
                Assert.Null(ch.name);
                _ = new SpriteGlyph();
                Assert.Empty(asset.spriteCharacterTable);
                Assert.Empty(asset.spriteCharacterLookupTable);
                asset.UpdateLookupTables();

                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteCharacter.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteCharacter.name", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteGlyph.ctor", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterTable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteAsset.spriteCharacterLookupTable", StringComparison.Ordinal));
                Assert.Contains(capture.Logs, e => e.Message.Contains("UnityEngine.TextCore.Text.SpriteAsset.UpdateLookupTables", StringComparison.Ordinal));
            }
            finally
            {
                Object.DestroyImmediate(asset);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
