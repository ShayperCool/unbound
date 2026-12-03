using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.TextCore.Text;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class TextCorePropertyDrawerUtilitiesTests
    {
        [Fact]
        public void LookupCachingRefreshAndClearMatchMeasured6000_0()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            TextCorePropertyDrawerUtilities.ClearGlyphProxyLookups();
            var fa = ScriptableObject.CreateInstance<FontAsset>();
            var fa2 = ScriptableObject.CreateInstance<FontAsset>();
            try
            {
                fa.glyphTable.Add(new Glyph(65, new GlyphMetrics(20.5f, 24.25f, 1.5f, 22f, 25f), new GlyphRect(14, 15, 20, 24), 1f, 0));
                fa2.glyphTable.Add(new Glyph(99, new GlyphMetrics(3f, 4f, 0.5f, 3.5f, 5f), new GlyphRect(1, 2, 3, 4), 1f, 0));
                var so1a = new SerializedObject(fa);
                var so1b = new SerializedObject(fa);
                var so2 = new SerializedObject(fa2);

                var d1 = TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a);
                Assert.Same(d1, TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a));
                Assert.NotSame(d1, TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1b));
                Assert.Single(d1);
                Assert.Equal(new GlyphRect(14, 15, 20, 24), d1[65].glyphRect);
                Assert.Equal(new GlyphMetrics(20.5f, 24.25f, 1.5f, 22f, 25f), d1[65].metrics);

                // Direct property-helper methods including high-bit uint index and null guards.
                var glyphElem = so1a.FindProperty("m_GlyphTable").GetArrayElementAtIndex(0);
                Assert.Equal(new GlyphRect(14, 15, 20, 24), TextCorePropertyDrawerUtilities.GetGlyphRectFromGlyphSerializedProperty(glyphElem));
                Assert.Equal(new GlyphMetrics(20.5f, 24.25f, 1.5f, 22f, 25f), TextCorePropertyDrawerUtilities.GetGlyphMetricsFromGlyphSerializedProperty(glyphElem));
                var proxy = TextCorePropertyDrawerUtilities.GetGlyphProxyFromSerializedProperty(glyphElem);
                Assert.Equal(65u, proxy.index);
                Assert.Equal(0, proxy.atlasIndex);
                Assert.Throws<NullReferenceException>(() => TextCorePropertyDrawerUtilities.GetGlyphRectFromGlyphSerializedProperty(null));
                Assert.Throws<NullReferenceException>(() => TextCorePropertyDrawerUtilities.GetGlyphMetricsFromGlyphSerializedProperty(null));
                Assert.Throws<NullReferenceException>(() => TextCorePropertyDrawerUtilities.GetGlyphProxyFromSerializedProperty(null));

                // High-bit uint index (> int.MaxValue) round-trips without sign truncation.
                fa2.glyphTable.Add(new Glyph(2147483649u, new GlyphMetrics(1f, 2f, 0f, 1f, 2f), new GlyphRect(0, 0, 1, 2), 1f, 0));
                so2.Update();
                var highElem = so2.FindProperty("m_GlyphTable").GetArrayElementAtIndex(1);
                Assert.Equal(2147483649u, TextCorePropertyDrawerUtilities.GetGlyphProxyFromSerializedProperty(highElem).index);
                fa2.glyphTable.RemoveAt(1);
                so2.Update();

                // Refreshing an uncached SerializedObject is a no-op and preserves s_RefreshGlyphProxyLookup.
                TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup = true;
                TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup(so2);
                Assert.True(TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup);
                fa2.glyphTable.Add(new Glyph(100, new GlyphMetrics(1f, 2f, 0f, 1f, 2f), new GlyphRect(0, 0, 1, 2), 1f, 0));
                so2.Update();
                var d2 = TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so2);
                Assert.Equal(2, d2.Count);

                // Refreshing a cached SerializedObject updates in-place and clears s_RefreshGlyphProxyLookup.
                fa.glyphTable.Add(new Glyph(66, new GlyphMetrics(5f, 6f, 0f, 5f, 7f), new GlyphRect(1, 2, 5, 6), 1f, 1));
                so1a.Update();
                Assert.Single(TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a));
                TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup = true;
                TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup(so1a);
                Assert.False(TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup);
                var d1Refreshed = TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a);
                Assert.Same(d1, d1Refreshed);
                Assert.Equal(2, d1Refreshed.Count);
                Assert.Equal(1, d1Refreshed[66].atlasIndex);

                // Refreshing a cached SerializedObject whose repopulation throws preserves s_RefreshGlyphProxyLookup.
                fa.glyphTable.Add(new Glyph(66, new GlyphMetrics(1f, 1f, 0f, 1f, 1f), new GlyphRect(0, 0, 1, 1), 1f, 0));
                so1a.Update();
                TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup = true;
                Assert.Throws<ArgumentException>(() => TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup(so1a));
                Assert.True(TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup);
                fa.glyphTable.RemoveAt(fa.glyphTable.Count - 1);
                so1a.Update();

                // Clear drops cached entries so next Get returns a fresh dictionary.
                TextCorePropertyDrawerUtilities.ClearGlyphProxyLookups();
                var d1AfterClear = TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a);
                Assert.NotSame(d1, d1AfterClear);

                // EditStartupDomainReload.ClearDomainState clears lookup cache and resets s_RefreshGlyphProxyLookup.
                TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup = true;
                EditStartupDomainReload.ClearDomainState(null);
                Assert.False(TextCorePropertyDrawerUtilities.s_RefreshGlyphProxyLookup);
                Assert.NotSame(d1AfterClear, TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so1a));

                Assert.Throws<ArgumentNullException>(() => TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(null));
                Assert.Throws<ArgumentNullException>(() => TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup(null));
            }
            finally
            {
                TextCorePropertyDrawerUtilities.ClearGlyphProxyLookups();
                Object.DestroyImmediate(fa);
                Object.DestroyImmediate(fa2);
            }
        }

        [Fact]
        public void TryGetAtlasTextureAndMaterialMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var tex0 = new Texture2D(16, 16, TextureFormat.RGBA32, false) { name = "Tex0" };
            var tex1 = new Texture2D(16, 16, TextureFormat.RGBA32, false) { name = "Tex1" };
            var fa = ScriptableObject.CreateInstance<FontAsset>();
            try
            {
                fa.atlasTextures = new[] { tex0, tex1, null };
                var so = new SerializedObject(fa);
                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.SDFAA;
                so.FindProperty("m_AtlasPadding").intValue = 7;
                so.ApplyModifiedPropertiesWithoutUndo();

                Assert.True(TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, 0, out var got0));
                Assert.Same(tex0, got0);
                Assert.True(TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, 1, out var got1));
                Assert.Same(tex1, got1);
                Assert.False(TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, 2, out var got2));
                Assert.Null(got2);
                Assert.Throws<NullReferenceException>(() => TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, 3, out _));
                Assert.Throws<NullReferenceException>(() => TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, -1, out _));

                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var sdfMat1));
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex1, out var sdfMat2));
                Assert.Same(sdfMat1, sdfMat2);
                Assert.Equal("Hidden/TextCore/Distance Field SSD", sdfMat1.shader.name);
                Assert.Equal(8f, sdfMat1.GetFloat(TextShaderUtilities.ID_GradientScale));
                Assert.Same(tex1, sdfMat1.mainTexture);

                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.SMOOTH;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var bmpMat));
                Assert.Equal("Hidden/Internal-GUITextureClipText", bmpMat.shader.name);
                Assert.Same(tex0, bmpMat.mainTexture);
                bmpMat.color = Color.red;
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex1, out var bmpMat2));
                Assert.Same(bmpMat, bmpMat2);
                Assert.Equal(Color.white, bmpMat2.color);

                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.COLOR;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex1, out var colMat));
                Assert.Equal("Hidden/Internal-GUITextureClip", colMat.shader.name);
                Assert.Same(tex1, colMat.mainTexture);
                colMat.color = Color.red;
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var colMat2));
                Assert.Same(colMat, colMat2);
                Assert.Equal(Color.white, colMat2.color);

                // Non-enum raw bitmasks: color bit without bitmap bit routes to SDF; color+bitmap bits route to Bitmap.
                so.FindProperty("m_AtlasRenderMode").intValue = 65536;
                so.FindProperty("m_AtlasPadding").intValue = 4;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var rawColorOnlyMat));
                Assert.Equal("Hidden/TextCore/Distance Field SSD", rawColorOnlyMat.shader.name);
                Assert.Equal(5f, rawColorOnlyMat.GetFloat(TextShaderUtilities.ID_GradientScale));

                so.FindProperty("m_AtlasRenderMode").intValue = 65552;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var rawColorBitmapMat));
                Assert.Equal("Hidden/Internal-GUITextureClipText", rawColorBitmapMat.shader.name);

                // EditStartupDomainReload.ClearDomainState clears cached preview materials so fresh instances are created.
                EditStartupDomainReload.ClearDomainState(null);
                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.COLOR;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var colMatAfterReload));
                Assert.NotSame(colMat, colMatAfterReload);
                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.SMOOTH;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var bmpMatAfterReload));
                Assert.NotSame(bmpMat, bmpMatAfterReload);
                so.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.SDFAA;
                so.ApplyModifiedPropertiesWithoutUndo();
                Assert.True(TextCorePropertyDrawerUtilities.TryGetMaterial(so, tex0, out var sdfMatAfterReload));
                Assert.NotSame(sdfMat1, sdfMatAfterReload);
            }
            finally
            {
                Object.DestroyImmediate(fa);
                Object.DestroyImmediate(tex0);
                Object.DestroyImmediate(tex1);
            }
        }

        static int StubHits(string member)
        {
            foreach (var entry in Unbound.Runtime.Stubs.HitReport())
                if (entry.Key == member)
                    return entry.Value;
            return 0;
        }

        [Fact]
        public void UnmeasuredFamilyReportsStubNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var fa = ScriptableObject.CreateInstance<FontAsset>();
            try
            {
                var so = new SerializedObject(fa);
                string[] members =
                {
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.ClearGlyphProxyLookups",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.GetGlyphRectFromGlyphSerializedProperty",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.GetGlyphMetricsFromGlyphSerializedProperty",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.GetGlyphProxyFromSerializedProperty",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject",
                    "UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities.TryGetMaterial",
                };
                var before = new int[members.Length];
                for (int i = 0; i < members.Length; i++)
                    before[i] = StubHits(members[i]);

                TextCorePropertyDrawerUtilities.ClearGlyphProxyLookups();
                TextCorePropertyDrawerUtilities.RefreshGlyphProxyLookup(so);
                Assert.Empty(TextCorePropertyDrawerUtilities.GetGlyphProxyLookupDictionary(so));
                Assert.Equal(default(GlyphRect), TextCorePropertyDrawerUtilities.GetGlyphRectFromGlyphSerializedProperty(null));
                Assert.Equal(default(GlyphMetrics), TextCorePropertyDrawerUtilities.GetGlyphMetricsFromGlyphSerializedProperty(null));
                Assert.Equal(default(UnityEditor.TextCore.Text.GlyphProxy), TextCorePropertyDrawerUtilities.GetGlyphProxyFromSerializedProperty(null));
                Assert.False(TextCorePropertyDrawerUtilities.TryGetAtlasTextureFromSerializedObject(so, 0, out var tex));
                Assert.Null(tex);
                Assert.False(TextCorePropertyDrawerUtilities.TryGetMaterial(so, null, out var mat));
                Assert.Null(mat);

                for (int i = 0; i < members.Length; i++)
                    Assert.Equal(before[i] + 1, StubHits(members[i]));
            }
            finally
            {
                Object.DestroyImmediate(fa);
            }
        }
    }
}
