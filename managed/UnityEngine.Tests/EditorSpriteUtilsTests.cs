using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorSpriteUtilsTests
    {
        static int StubHits(string id) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == id).Value;

        static Texture2D MakeClear(int w, int h, bool mipChain = false, bool linear = false)
        {
            var tex = new Texture2D(w, h, TextureFormat.RGBA32, mipChain, linear);
            tex.SetPixels32(new Color32[w * h]);
            tex.Apply(mipChain, false);
            return tex;
        }

        static void FillRect(Texture2D tex, int x0, int y0, int rw, int rh, Color32 color)
        {
            for (int y = y0; y < y0 + rh; y++)
                for (int x = x0; x < x0 + rw; x++)
                    tex.SetPixel(x, y, color);
        }

        [Fact]
        public void InternalSpriteUtility_GridAndAutomaticSlicing_MatchMeasured6000_0()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var inst = new InternalSpriteUtility();
            Assert.IsType<InternalSpriteUtility>(inst);
            Assert.Throws<ArgumentNullException>(() =>
                InternalSpriteUtility.GenerateGridSpriteRectangles(null, Vector2.zero, new Vector2(8, 8), Vector2.zero, false));
            Assert.Throws<ArgumentNullException>(() =>
                InternalSpriteUtility.GenerateGridSpriteRectangles(null, Vector2.zero, new Vector2(8, 8), Vector2.zero));
            Assert.Throws<ArgumentNullException>(() =>
                InternalSpriteUtility.GenerateAutomaticSpriteRectangles(null, 4, 0));

            var gridTex = MakeClear(16, 16);
            var autoTex = MakeClear(32, 32);
            var diagTex = MakeClear(16, 16);
            var nestTex = MakeClear(20, 20);
            var tieTex = MakeClear(24, 24);
            var unrdTex = MakeClear(16, 16);
            try
            {
                FillRect(gridTex, 2, 10, 4, 4, new Color32(255, 255, 255, 255));
                FillRect(gridTex, 10, 2, 4, 4, new Color32(255, 255, 255, 1));
                gridTex.Apply(false, false);

                Assert.Equal(new[] { new Rect(0, 8, 8, 8), new Rect(8, 0, 8, 8) },
                    InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, false));
                Assert.Equal(new[] { new Rect(0, 8, 8, 8), new Rect(8, 0, 8, 8) },
                    InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero));
                Assert.Equal(4,
                    InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, true).Length);

                var frac = InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), true);
                Assert.Equal(4, frac.Length);
                Assert.Equal(1f, frac[0].x);
                Assert.Equal(9.6f, frac[0].y, 3);
                Assert.Equal(7f, frac[1].x);
                Assert.Equal(4.6f, frac[2].y, 3);

                // Degenerate zero/negative size or non-positive step terminates cleanly.
                Assert.Empty(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(0, 8), Vector2.zero, true));
                Assert.Single(InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, Vector2.zero, new Vector2(8, 8), new Vector2(-8, -8), true));

                // Multiple islands + small island absorption + extrude clamping
                FillRect(autoTex, 2, 2, 6, 6, new Color32(255, 0, 0, 255));
                FillRect(autoTex, 20, 2, 6, 6, new Color32(0, 255, 0, 255));
                FillRect(autoTex, 4, 20, 6, 6, new Color32(0, 0, 255, 255));
                FillRect(autoTex, 18, 22, 6, 6, new Color32(255, 255, 0, 255));
                FillRect(autoTex, 16, 4, 2, 2, new Color32(255, 255, 255, 255));
                autoTex.Apply(false, false);

                Assert.Equal(
                    new[] { new Rect(4, 20, 6, 6), new Rect(18, 22, 6, 6), new Rect(2, 2, 6, 6), new Rect(16, 2, 10, 6) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 4, 0));
                Assert.Equal(
                    new[] { new Rect(1, 17, 12, 12), new Rect(15, 19, 12, 12), new Rect(0, 0, 11, 11), new Rect(13, 0, 16, 11) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 4, 3));
                Assert.Empty(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(autoTex, 20, 0));

                // Diagonal 8-connectivity merges touching corners
                FillRect(diagTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255));
                FillRect(diagTex, 6, 6, 4, 4, new Color32(0, 255, 0, 255));
                diagTex.Apply(false, false);
                Assert.Equal(new[] { new Rect(2, 2, 8, 8) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(diagTex, 2, 0));

                // Nested containment discards inner island
                FillRect(nestTex, 2, 2, 14, 2, new Color32(255, 0, 0, 255));
                FillRect(nestTex, 2, 14, 14, 2, new Color32(255, 0, 0, 255));
                FillRect(nestTex, 2, 2, 2, 14, new Color32(255, 0, 0, 255));
                FillRect(nestTex, 14, 2, 2, 14, new Color32(255, 0, 0, 255));
                FillRect(nestTex, 7, 7, 4, 4, new Color32(0, 255, 0, 255));
                nestTex.Apply(false, false);
                Assert.Equal(new[] { new Rect(2, 2, 14, 14) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(nestTex, 4, 0));

                // Same-x row-band yMax ordering
                FillRect(tieTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255));
                FillRect(tieTex, 2, 8, 4, 4, new Color32(0, 255, 0, 255));
                FillRect(tieTex, 10, 2, 4, 12, new Color32(0, 0, 255, 255));
                tieTex.Apply(false, false);
                Assert.Equal(new[] { new Rect(2, 8, 4, 4), new Rect(10, 2, 4, 12), new Rect(2, 2, 4, 4) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(tieTex, 2, 0));

                // Non-readable runtime texture still slices from engine texels
                FillRect(unrdTex, 2, 2, 6, 6, new Color32(255, 255, 255, 255));
                unrdTex.Apply(false, true);
                Assert.Equal(new[] { new Rect(0, 0, 8, 8) },
                    InternalSpriteUtility.GenerateGridSpriteRectangles(unrdTex, Vector2.zero, new Vector2(8, 8), Vector2.zero, false));
                Assert.Equal(new[] { new Rect(2, 2, 6, 6) },
                    InternalSpriteUtility.GenerateAutomaticSpriteRectangles(unrdTex, 2, 0));

                // Grid fractional negative padding (steps by (int)((int)(x + pad) + size))
                var fracNeg = InternalSpriteUtility.GenerateGridSpriteRectangles(gridTex, new Vector2(1, 1), new Vector2(5.5f, 5.5f), new Vector2(-0.5f, -0.5f), true);
                Assert.Equal(9, fracNeg.Length);
                Assert.Equal(new Rect(1, 9.5f, 5.5f, 5.5f), fracNeg[0]);
                Assert.Equal(new Rect(5, 9.5f, 5.5f, 5.5f), fracNeg[1]);
                Assert.Equal(new Rect(9, 1.5f, 5.5f, 5.5f), fracNeg[8]);

                // Fractional keepEmptyRects=false boundary pixels: (int) truncation on y0=4.6 and x1=6.6
                var fracBoundY = MakeClear(16, 16);
                var fracBoundX = MakeClear(16, 16);
                try
                {
                    fracBoundY.SetPixel(4, 4, new Color32(255, 255, 255, 255));
                    fracBoundY.Apply(false, false);
                    Assert.Equal(new[] { new Rect(1, 4.6f, 5.6f, 4.4f) },
                        InternalSpriteUtility.GenerateGridSpriteRectangles(fracBoundY, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), false));

                    fracBoundX.SetPixel(6, 5, new Color32(255, 255, 255, 255));
                    fracBoundX.Apply(false, false);
                    Assert.Empty(
                        InternalSpriteUtility.GenerateGridSpriteRectangles(fracBoundX, new Vector2(1.7f, 2.3f), new Vector2(5.6f, 4.4f), new Vector2(1.5f, 1.5f), false));
                }
                finally
                {
                    Object.DestroyImmediate(fracBoundY);
                    Object.DestroyImmediate(fracBoundX);
                }

                // Arch scanned after two earlier inner islands removes BOTH inner islands
                var archTex = MakeClear(24, 16);
                var touchTex = MakeClear(24, 24);
                var unionDownTex = MakeClear(28, 20);
                var distTex = MakeClear(32, 8);
                var twoSmallTex = MakeClear(24, 8);
                try
                {
                    FillRect(archTex, 4, 2, 4, 4, new Color32(255, 0, 0, 255));
                    FillRect(archTex, 10, 2, 4, 4, new Color32(0, 255, 0, 255));
                    FillRect(archTex, 18, 2, 2, 10, new Color32(0, 0, 255, 255));
                    FillRect(archTex, 2, 10, 18, 2, new Color32(0, 0, 255, 255));
                    FillRect(archTex, 2, 3, 2, 9, new Color32(0, 0, 255, 255));
                    archTex.Apply(false, false);
                    Assert.Equal(new[] { new Rect(2, 2, 18, 10) },
                        InternalSpriteUtility.GenerateAutomaticSpriteRectangles(archTex, 4, 0));

                    // Touching extruded rows (inclusive y overlap matches Editor)
                    FillRect(touchTex, 2, 2, 4, 4, new Color32(255, 0, 0, 255));
                    FillRect(touchTex, 10, 10, 4, 4, new Color32(0, 255, 0, 255));
                    touchTex.Apply(false, false);
                    Assert.Equal(new[] { new Rect(0, 0, 8, 8), new Rect(8, 8, 8, 8) },
                        InternalSpriteUtility.GenerateAutomaticSpriteRectangles(touchTex, 4, 2));

                    // Downward UnionRect pivot ordering (last-element pivot matches Editor)
                    FillRect(unionDownTex, 0, 2, 4, 4, new Color32(255, 0, 0, 255));
                    FillRect(unionDownTex, 22, 11, 4, 4, new Color32(0, 255, 0, 255));
                    FillRect(unionDownTex, 14, 12, 4, 4, new Color32(0, 0, 255, 255));
                    FillRect(unionDownTex, 14, 2, 2, 2, new Color32(255, 255, 255, 255));
                    unionDownTex.Apply(false, false);
                    Assert.Equal(new[] { new Rect(0, 2, 4, 4), new Rect(14, 2, 4, 14), new Rect(22, 11, 4, 4) },
                        InternalSpriteUtility.GenerateAutomaticSpriteRectangles(unionDownTex, 4, 0));

                    // Edge distance metric for small-island absorption
                    FillRect(distTex, 0, 0, 20, 4, new Color32(255, 0, 0, 255));
                    FillRect(distTex, 25, 0, 4, 4, new Color32(0, 255, 0, 255));
                    FillRect(distTex, 21, 0, 2, 2, new Color32(255, 255, 255, 255));
                    distTex.Apply(false, false);
                    Assert.Equal(new[] { new Rect(0, 0, 23, 4), new Rect(25, 0, 4, 4) },
                        InternalSpriteUtility.GenerateAutomaticSpriteRectangles(distTex, 4, 0));

                    // Two small islands: reverse in-place mutating absorption order matches Editor
                    FillRect(twoSmallTex, 0, 0, 4, 4, new Color32(255, 0, 0, 255));
                    FillRect(twoSmallTex, 20, 0, 4, 4, new Color32(0, 255, 0, 255));
                    FillRect(twoSmallTex, 10, 0, 2, 2, new Color32(255, 255, 255, 255));
                    FillRect(twoSmallTex, 15, 2, 2, 2, new Color32(255, 255, 0, 255));
                    twoSmallTex.Apply(false, false);
                    Assert.Equal(new[] { new Rect(0, 0, 4, 4), new Rect(10, 0, 14, 4) },
                        InternalSpriteUtility.GenerateAutomaticSpriteRectangles(twoSmallTex, 4, 0));
                }
                finally
                {
                    Object.DestroyImmediate(archTex);
                    Object.DestroyImmediate(touchTex);
                    Object.DestroyImmediate(unionDownTex);
                    Object.DestroyImmediate(distTex);
                    Object.DestroyImmediate(twoSmallTex);
                }
            }
            finally
            {
                Object.DestroyImmediate(gridTex);
                Object.DestroyImmediate(autoTex);
                Object.DestroyImmediate(diagTex);
                Object.DestroyImmediate(nestTex);
                Object.DestroyImmediate(tieTex);
                Object.DestroyImmediate(unrdTex);
            }
        }

        [Fact]
        public void PreviewHelpers_SpriteUtilityWindow_And_TextureUtil_MatchMeasured6000_0()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var ph = new PreviewHelpers();
            Assert.IsType<PreviewHelpers>(ph);

            int w = 64, h = 64;
            PreviewHelpers.AdjustWidthAndHeightForStaticPreview(16, 16, ref w, ref h);
            Assert.Equal((16, 16), (w, h));

            w = 64; h = 64;
            PreviewHelpers.AdjustWidthAndHeightForStaticPreview(512, 4, ref w, ref h);
            Assert.Equal((64, 2), (w, h));

            w = 1; h = 1;
            PreviewHelpers.AdjustWidthAndHeightForStaticPreview(64, 64, ref w, ref h);
            Assert.Equal((2, 2), (w, h));

            // SpriteUtilityWindow
            int applyCount = 0;
            SpriteUtilityWindow.SetApplySpriteEditorWindow(() => applyCount++);
            SpriteUtilityWindow.ApplySpriteEditorWindow();
            Assert.Equal(1, applyCount);
            SpriteUtilityWindow.SetApplySpriteEditorWindow(null);
            SpriteUtilityWindow.ApplySpriteEditorWindow();
            Assert.Equal(1, applyCount);

            #pragma warning disable 618
            int showCalls = 0;
            SpriteUtilityWindow.SetShowSpriteEditorWindow(() => { showCalls++; return true; });
            Assert.True(SpriteUtilityWindow.ShowSpriteEditorWindow());
            Assert.Equal(1, showCalls);
            #pragma warning restore 618

            // TextureUtil
            var tPotNoMip = new Texture2D(16, 32, TextureFormat.RGBA32, false, false);
            var tPotMip = new Texture2D(16, 32, TextureFormat.RGBA32, true, true);
            var tNpot = new Texture2D(10, 12, TextureFormat.RGBA32, false, false);
            var rt = new RenderTexture(32, 16, 0);
            var cube = new Cubemap(8, TextureFormat.RGBA32, true);
            var t3d = new Texture3D(4, 4, 4, TextureFormat.RGBA32, false);
            var t3dSrgb = new Texture3D(4, 4, 4, UnityEngine.Experimental.Rendering.GraphicsFormat.R8G8B8A8_SRGB, UnityEngine.Experimental.Rendering.TextureCreationFlags.None);
            var tArr = new Texture2DArray(8, 8, 3, TextureFormat.RGBA32, true);
            var tArrLin = new Texture2DArray(8, 8, 3, TextureFormat.RGBA32, false, true);
            var cubeArrSrgb = new CubemapArray(4, 2, TextureFormat.RGBA32, false, false);
            var cubeArrLin = new CubemapArray(4, 2, TextureFormat.RGBA32, false, true);
            try
            {
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetMipmapCount(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.HasMipMap(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetGPUWidth(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetGPUHeight(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.IsNonPowerOfTwo(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetLinearSampled(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetTexelSizeVector(null));
                Assert.Throws<ArgumentNullException>(() => TextureUtil.GetStorageMemorySizeLong(null));

                Assert.Equal(1, TextureUtil.GetMipmapCount(tPotNoMip));
                Assert.Equal(6, TextureUtil.GetMipmapCount(tPotMip));
                Assert.False(TextureUtil.HasMipMap(tPotNoMip));
                Assert.True(TextureUtil.HasMipMap(tPotMip));
                Assert.Equal(16, TextureUtil.GetGPUWidth(tPotNoMip));
                Assert.Equal(32, TextureUtil.GetGPUHeight(tPotNoMip));
                Assert.False(TextureUtil.IsNonPowerOfTwo(tPotNoMip));
                Assert.True(TextureUtil.IsNonPowerOfTwo(tNpot));
                Assert.Equal(50, TextureUtil.GetDefaultCompressionQuality());
                Assert.False(TextureUtil.GetLinearSampled(tPotNoMip));
                Assert.True(TextureUtil.GetLinearSampled(tPotMip));
                Assert.False(TextureUtil.GetLinearSampled(tArr));
                Assert.True(TextureUtil.GetLinearSampled(tArrLin));
                Assert.True(TextureUtil.GetLinearSampled(t3d));
                Assert.False(TextureUtil.GetLinearSampled(t3dSrgb));
                Assert.True(TextureUtil.GetLinearSampled(cube));
                Assert.False(TextureUtil.GetLinearSampled(cubeArrSrgb));
                Assert.True(TextureUtil.GetLinearSampled(cubeArrLin));
                Assert.True(TextureUtil.GetLinearSampled(rt));
                Assert.Equal(new Vector4(1f / 16f, 1f / 32f, 16f, 32f), TextureUtil.GetTexelSizeVector(tPotNoMip));

                Assert.Equal(2048L, TextureUtil.GetStorageMemorySizeLong(tPotNoMip));
                Assert.Equal(2732L, TextureUtil.GetStorageMemorySizeLong(tPotMip));
                Assert.Equal(2040L, TextureUtil.GetStorageMemorySizeLong(cube));
                Assert.Equal(256L, TextureUtil.GetStorageMemorySizeLong(t3d));
                Assert.Equal(1020L, TextureUtil.GetStorageMemorySizeLong(tArr));
                Assert.Equal(0L, TextureUtil.GetStorageMemorySizeLong(rt));

                Assert.True(TextureUtil.IsRGBMUsageMode(TextureUsageMode.BakedLightmapRGBM));
                Assert.True(TextureUtil.IsRGBMUsageMode(TextureUsageMode.RGBMEncoded));
                Assert.True(TextureUtil.IsRGBMUsageMode(TextureUsageMode.RealtimeLightmapRGBM));
                Assert.False(TextureUtil.IsRGBMUsageMode(TextureUsageMode.Default));
                Assert.True(TextureUtil.IsDoubleLDRUsageMode(TextureUsageMode.BakedLightmapDoubleLDR));
                Assert.True(TextureUtil.IsDoubleLDRUsageMode(TextureUsageMode.DoubleLDR));
                Assert.False(TextureUtil.IsDoubleLDRUsageMode(TextureUsageMode.RGBMEncoded));
            }
            finally
            {
                Object.DestroyImmediate(tPotNoMip);
                Object.DestroyImmediate(tPotMip);
                Object.DestroyImmediate(tNpot);
                Object.DestroyImmediate(rt);
                Object.DestroyImmediate(cube);
                Object.DestroyImmediate(t3d);
                Object.DestroyImmediate(t3dSrgb);
                Object.DestroyImmediate(tArr);
                Object.DestroyImmediate(tArrLin);
                Object.DestroyImmediate(cubeArrSrgb);
                Object.DestroyImmediate(cubeArrLin);
            }
        }

        [Fact]
        public void SpriteUtility_SavedRenderTarget_And_SpriteInspector_MatchMeasured6000_0()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            // SavedRenderTargetState, rawViewportRect, rawScissorRect, SetRenderTextureNoViewport & GL matrix stack
            var rtA = RenderTexture.GetTemporary(128, 128, 0);
            var rtB = RenderTexture.GetTemporary(64, 64, 0);
            var origRt = RenderTexture.active;
            var origVp = ShaderUtil.rawViewportRect;
            var origScissor = GfxStream.Current.Scissor;
            var origMv = GL.modelview;
            try
            {
                // RenderTexture.active updates effective rawViewportRect to full target (even after earlier GL.Viewport)
                GL.Viewport(new Rect(0, 0, 10, 10));
                RenderTexture.active = rtA;
                Assert.Equal(new Rect(0, 0, 128, 128), ShaderUtil.rawViewportRect);

                // SetRenderTextureNoViewport preserves active viewport across target switch
                GL.Viewport(new Rect(8, 12, 32, 24));
                Assert.Equal(new Rect(8, 12, 32, 24), ShaderUtil.rawViewportRect);
                EditorGUIUtility.SetRenderTextureNoViewport(rtB);
                Assert.Same(rtB, RenderTexture.active);
                Assert.Equal(new Rect(8, 12, 32, 24), ShaderUtil.rawViewportRect);

                // rawScissorRect disabled vs enabled, plus SavedRenderTargetState restoring RT/viewport/scissor/modelview
                RenderTexture.active = rtA;
                GL.Viewport(new Rect(5, 7, 30, 20));
                GfxStream.Scissor(null);
                ShaderUtil.rawScissorRect = new Rect(1, 2, 10, 10);
                Assert.Equal(default, ShaderUtil.rawScissorRect);
                GfxStream.Scissor(new Rect(2, 4, 14, 12));
                Assert.Equal(new Rect(2, 4, 14, 12), ShaderUtil.rawScissorRect);
                GL.LoadIdentity();

                var saved = new SavedRenderTargetState();
                RenderTexture.active = rtB;
                GL.Viewport(new Rect(0, 0, 16, 16));
                ShaderUtil.rawScissorRect = new Rect(3, 4, 6, 8);
                GL.MultMatrix(Matrix4x4.Translate(new Vector3(10, 20, 30)));
                saved.Restore();

                Assert.Same(rtA, RenderTexture.active);
                Assert.Equal(new Rect(5, 7, 30, 20), ShaderUtil.rawViewportRect);
                Assert.Equal(new Rect(2, 4, 14, 12), ShaderUtil.rawScissorRect);
                Assert.Equal(Matrix4x4.identity, GL.modelview);

                // Setting zero scissor rect while enabled leaves active scissor unchanged (matches Editor)
                ShaderUtil.rawScissorRect = new Rect(0, 0, 0, 0);
                Assert.Equal(new Rect(2, 4, 14, 12), ShaderUtil.rawScissorRect);

                // Mip-level target binding reflects mip dimensions in rawViewportRect
                Graphics.SetRenderTarget(rtA, 1);
                Assert.Equal(new Rect(0, 0, 64, 64), ShaderUtil.rawViewportRect);
            }
            finally
            {
                GfxStream.Scissor(origScissor);
                GL.modelview = origMv;
                RenderTexture.active = origRt;
                ShaderUtil.rawViewportRect = origVp;
                RenderTexture.ReleaseTemporary(rtA);
                RenderTexture.ReleaseTemporary(rtB);
            }

            // SpriteUtility null / non-asset helpers
            Assert.False(UnityEditor.SpriteUtility.ExistingAssets(Array.Empty<Object>()));
            Assert.Throws<NullReferenceException>(() => UnityEditor.SpriteUtility.ExistingAssets(null));
            Assert.Throws<NullReferenceException>(() => UnityEditor.SpriteUtility.ExistingAssets(new Object[] { null }));

            var tex = MakeClear(8, 8);
            var sprite = Sprite.Create(tex, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f));
            sprite.name = "HeroSprite";
            var unnamed = Sprite.Create(tex, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f));
            unnamed.name = "";
            GameObject dropped = null, droppedUnnamed = null;
            Editor spriteEditor = null;
            SpriteInspector standaloneInspector = null;
            string prevProjectPath = ProjectInfo.ProjectPath;
            string tempProject = Path.Combine(Path.GetTempPath(), "unbound-sprite-utils-" + Guid.NewGuid().ToString("N"));
            try
            {
                Assert.Null(UnityEditor.SpriteUtility.RemapObjectToSprite(null));
                Assert.Same(sprite, UnityEditor.SpriteUtility.RemapObjectToSprite(sprite));
                Assert.Null(UnityEditor.SpriteUtility.RemapObjectToSprite(tex));
                Assert.Empty(UnityEditor.SpriteUtility.TextureToSprites(null));
                Assert.Empty(UnityEditor.SpriteUtility.TextureToSprites(tex));
                Assert.Null(UnityEditor.SpriteUtility.TextureToSprite(tex));
                Assert.Null(UnityEditor.SpriteUtility.CreateTemporaryDuplicate(null, 8, 8));
                Assert.Null(UnityEditor.SpriteUtility.RenderStaticPreview(null, Color.white, 32, 32));
                Assert.Null(SpriteInspector.BuildPreviewTexture(null, null, false, 32, 32));

                // External drag in Mode2D emits Stubs.Ignored loudly
                Directory.CreateDirectory(Path.Combine(tempProject, "ProjectSettings"));
                File.WriteAllText(Path.Combine(tempProject, "ProjectSettings", "EditorSettings.asset"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!159 &1\nEditorSettings:\n  m_DefaultBehaviorMode: 1\n");
                ProjectInfo.ProjectPath = tempProject;
                SettingsAssets.Reset();
                Assert.Equal(EditorBehaviorMode.Mode2D, EditorSettings.defaultBehaviorMode);
                int hitsBefore = StubHits("UnityEditor.SpriteUtility.GetSpriteFromPathsOrObjects");
                var ext = UnityEditor.SpriteUtility.GetSpriteFromPathsOrObjects(Array.Empty<Object>(), new[] { "/tmp/external.png" }, EventType.DragPerform);
                Assert.Empty(ext);
                Assert.True(StubHits("UnityEditor.SpriteUtility.GetSpriteFromPathsOrObjects") > hitsBefore);

                // DropSpriteToSceneToCreateGO
                dropped = UnityEditor.SpriteUtility.DropSpriteToSceneToCreateGO(sprite, new Vector3(1, 2, 3));
                Assert.Equal("HeroSprite", dropped.name);
                Assert.Equal(new Vector3(1, 2, 3), dropped.transform.position);
                Assert.Same(sprite, dropped.GetComponent<SpriteRenderer>()?.sprite);
                Assert.Same(dropped, Selection.activeObject);

                droppedUnnamed = UnityEditor.SpriteUtility.DropSpriteToSceneToCreateGO(unnamed, Vector3.zero);
                Assert.Equal("Sprite", droppedUnnamed.name);

                // SpriteInspector via Editor.CreateEditor (including SerializedObject m_Pivot/m_ScriptableObjects and locale-invariant formatting)
                var attachedSo = ScriptableObject.CreateInstance<ScriptableObject>();
                attachedSo.name = "AttachedSO";
                sprite.AddScriptableObject(attachedSo);
                var prevCulture = System.Globalization.CultureInfo.CurrentCulture;
                try
                {
                    System.Globalization.CultureInfo.CurrentCulture = new System.Globalization.CultureInfo("de-DE");
                    spriteEditor = Editor.CreateEditor(sprite);
                }
                finally
                {
                    System.Globalization.CultureInfo.CurrentCulture = prevCulture;
                }
                Assert.IsType<SpriteInspector>(spriteEditor);
                Assert.True(spriteEditor.HasPreviewGUI());
                Assert.Equal("(8x8)", spriteEditor.GetInfoString());
                var soPivot = spriteEditor.serializedObject.FindProperty("m_Pivot");
                var soObjs = spriteEditor.serializedObject.FindProperty("m_ScriptableObjects");
                Assert.NotNull(soPivot);
                Assert.Equal(new Vector2(0.5f, 0.5f), soPivot.vector2Value);
                Assert.NotNull(soObjs);
                Assert.True(soObjs.isArray);
                Assert.Equal(1, soObjs.arraySize);
                Assert.Same(attachedSo, soObjs.GetArrayElementAtIndex(0).objectReferenceValue);
                var alignContent = typeof(SpriteInspector)
                    .GetField("m_SpriteAlignmentContent", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
                    ?.GetValue(spriteEditor) as GUIContent;
                Assert.Equal("X:0.5, Y:0.5", alignContent?.text);
                var gui = spriteEditor.CreateInspectorGUI();
                Assert.NotNull(gui);
                Assert.Equal(2, gui.childCount);
                Assert.IsType<IMGUIContainer>(gui[0]);
                var listView = Assert.IsType<ListView>(gui[1]);
                Assert.Equal("unity-list-m_ScriptableObjects", listView.name);
                Assert.Equal("ScriptableObjects", listView.headerTitle);
                Assert.Equal("m_ScriptableObjects", listView.bindingPath);
                var lvProp = Assert.IsType<SerializedProperty>(listView.userData);
                Assert.Equal("m_ScriptableObjects", lvProp.propertyPath);
                Assert.Equal(1, lvProp.arraySize);
                Object.DestroyImmediate(attachedSo);

                // Standalone defaultstate-style instantiation without targets does not throw in OnEnable
                standaloneInspector = ScriptableObject.CreateInstance<SpriteInspector>();
                Assert.NotNull(standaloneInspector);
                Assert.Null(standaloneInspector.targets);
                Assert.False(standaloneInspector.HasPreviewGUI());
                Assert.Equal("", standaloneInspector.GetInfoString());
                Assert.Throws<NullReferenceException>(() => _ = standaloneInspector.target);
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProjectPath;
                SettingsAssets.Reset();
                if (Directory.Exists(tempProject)) Directory.Delete(tempProject, true);
                Selection.activeObject = null;
                if (standaloneInspector != null) Object.DestroyImmediate(standaloneInspector);
                if (spriteEditor != null) Object.DestroyImmediate(spriteEditor);
                if (dropped != null) Object.DestroyImmediate(dropped);
                if (droppedUnnamed != null) Object.DestroyImmediate(droppedUnnamed);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(unnamed);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var tex = MakeClear(8, 8);
            var sprite = Sprite.Create(tex, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f));
            try
            {
                int gridBefore = StubHits("UnityEditorInternal.InternalSpriteUtility.GenerateGridSpriteRectangles");
                int autoBefore = StubHits("UnityEditorInternal.InternalSpriteUtility.GenerateAutomaticSpriteRectangles");
                int phBefore = StubHits("UnityEditor.PreviewHelpers.AdjustWidthAndHeightForStaticPreview");
                int suwBefore = StubHits("UnityEditor.SpriteUtilityWindow.ApplySpriteEditorWindow");
                int tuBefore = StubHits("UnityEditor.TextureUtil.GetMipmapCount");
                int dupBefore = StubHits("UnityEditor.SpriteUtility.CreateTemporaryDuplicate");
                int buildBefore = StubHits("UnityEditor.SpriteInspector.BuildPreviewTexture");
                int scissorBefore = StubHits("UnityEditor.ShaderUtil.rawScissorRect");
                int siCtorBefore = StubHits("UnityEditor.SpriteInspector.ctor");

                // Unmeasured release falls back to GenericInspector for Sprite (does not select SpriteInspector)
                var unmeasuredEditor = Editor.CreateEditor(sprite);
                try
                {
                    Assert.IsNotType<SpriteInspector>(unmeasuredEditor);
                    Assert.False(unmeasuredEditor.HasPreviewGUI());
                    Assert.Equal("", unmeasuredEditor.GetInfoString());
                    Assert.Equal(siCtorBefore, StubHits("UnityEditor.SpriteInspector.ctor"));
                }
                finally
                {
                    Object.DestroyImmediate(unmeasuredEditor);
                }

                _ = new InternalSpriteUtility();
                Assert.Empty(InternalSpriteUtility.GenerateGridSpriteRectangles(tex, Vector2.zero, new Vector2(4, 4), Vector2.zero, false));
                Assert.Empty(InternalSpriteUtility.GenerateAutomaticSpriteRectangles(tex, 2, 0));
                _ = new PreviewHelpers();
                int w = 32, h = 32;
                PreviewHelpers.AdjustWidthAndHeightForStaticPreview(8, 8, ref w, ref h);
                Assert.Equal((32, 32), (w, h));
                SpriteUtilityWindow.SetApplySpriteEditorWindow(() => { });
                SpriteUtilityWindow.ApplySpriteEditorWindow();
                Assert.Equal(0, TextureUtil.GetMipmapCount(tex));
                Assert.Equal(0L, TextureUtil.GetStorageMemorySizeLong(tex));
                Assert.Equal(Vector4.zero, TextureUtil.GetTexelSizeVector(tex));
                _ = ShaderUtil.rawScissorRect;
                _ = new SavedRenderTargetState();
                Assert.Null(UnityEditor.SpriteUtility.RemapObjectToSprite(sprite));
                Assert.Null(UnityEditor.SpriteUtility.CreateTemporaryDuplicate(tex, 8, 8));
                Assert.Null(SpriteInspector.BuildPreviewTexture(sprite, null, false, 32, 32));
                var directSi = ScriptableObject.CreateInstance<SpriteInspector>();
                try
                {
                    Assert.Equal("", directSi.GetInfoString());
                }
                finally
                {
                    Object.DestroyImmediate(directSi);
                }

                Assert.True(StubHits("UnityEditorInternal.InternalSpriteUtility.GenerateGridSpriteRectangles") > gridBefore);
                Assert.True(StubHits("UnityEditorInternal.InternalSpriteUtility.GenerateAutomaticSpriteRectangles") > autoBefore);
                Assert.True(StubHits("UnityEditor.PreviewHelpers.AdjustWidthAndHeightForStaticPreview") > phBefore);
                Assert.True(StubHits("UnityEditor.SpriteUtilityWindow.ApplySpriteEditorWindow") > suwBefore);
                Assert.True(StubHits("UnityEditor.TextureUtil.GetMipmapCount") > tuBefore);
                Assert.True(StubHits("UnityEditor.SpriteUtility.CreateTemporaryDuplicate") > dupBefore);
                Assert.True(StubHits("UnityEditor.SpriteInspector.BuildPreviewTexture") > buildBefore);
                Assert.True(StubHits("UnityEditor.ShaderUtil.rawScissorRect") > scissorBefore);
            }
            finally
            {
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }
    }
}
