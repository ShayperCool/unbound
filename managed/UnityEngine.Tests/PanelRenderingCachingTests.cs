using System;
using System.Runtime.CompilerServices;
using Unbound.UIElements;
using UnityEngine.UIElements;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    public sealed class PanelRenderingCachingTests
    {
        static (PanelSettings settings, BaseRuntimePanel panel, VisualElement box, Label label) CreatePanel()
        {
            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            var panel = settings.panel;
            var root = panel.visualTree;
            root.style.width = 400;
            root.style.height = 300;

            var box = new VisualElement();
            box.style.width = 120;
            box.style.height = 80;
            box.style.backgroundColor = new Color(0.2f, 0.4f, 0.8f, 1f);
            root.Add(box);

            var label = new Label("Hello");
            box.Add(label);

            panel.ValidateLayout();
            return (settings, panel, box, label);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static long MeasureAlloc(Action action, int iterations = 8)
        {
            action();
            action();
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) action();
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        [Fact]
        public void CleanPanelSkipsRepaintAndAllocatesZeroBytes()
        {
            var (settings, panel, _, _) = CreatePanel();
            try
            {
                var gpu = PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.True(gpu.BatchCount > 0);
                Assert.NotNull(gpu.Mesh);
                Assert.NotNull(gpu.ShaderInfo);

                int paintsBefore = PanelRendering.s_PaintCount;
                int meshUploadsBefore = PanelRendering.s_MeshUploadCount;
                int shaderUploadsBefore = PanelRendering.s_ShaderInfoUploadCount;

                long alloc = MeasureAlloc(() => PanelRendering.PreparePanel(panel, 400, 300, out _));

                Assert.Equal(paintsBefore, PanelRendering.s_PaintCount);
                Assert.Equal(meshUploadsBefore, PanelRendering.s_MeshUploadCount);
                Assert.Equal(shaderUploadsBefore, PanelRendering.s_ShaderInfoUploadCount);
                Assert.Equal(0L, alloc);
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        [Fact]
        public void MutationsInvalidateCacheImmediately()
        {
            var (settings, panel, box, label) = CreatePanel();
            var tex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
            try
            {
                // 1. Initial paint.
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                int paints = PanelRendering.s_PaintCount;
                int shaderUploads = PanelRendering.s_ShaderInfoUploadCount;

                // 2. Style background color change -> repaints mesh, skips unchanged shader info upload.
                box.style.backgroundColor = Color.red;
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                Assert.Equal(shaderUploads, PanelRendering.s_ShaderInfoUploadCount);
                paints = PanelRendering.s_PaintCount;

                // 3. Opacity change -> repaints AND updates shader info texture.
                box.style.opacity = 0.5f;
                panel.ValidateLayout();
                var gpu = PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                Assert.Equal(shaderUploads + 1, PanelRendering.s_ShaderInfoUploadCount);
                var (ox, oy) = UaShaderInfo.Texel(UaShaderInfo.OpacityPage(1), UaShaderInfo.InPage(1), 1);
                Assert.Equal(0.5f, gpu.ShaderInfo.GetPixel(ox, oy).a, 3);
                paints = PanelRendering.s_PaintCount;

                // 4. Transform (translate) change -> repaints.
                box.style.translate = new Translate(25, 10, 0);
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // 5. Layout change -> repaints.
                box.style.width = 200;
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // 6. Clip / overflow change -> repaints.
                box.style.overflow = Overflow.Hidden;
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // 7. Text change -> repaints.
                label.text = "Updated";
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // 8. Viewport size change -> repaints.
                PanelRendering.PreparePanel(panel, 800, 600, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // 9. Texture added, then resized, then destroyed -> each triggers repaint.
                // Readable textures bypass the dynamic atlas, exercising non-atlased resize detection.
                box.style.backgroundImage = new StyleBackground(tex);
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 800, 600, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                // Clean frame with texture: no repaint.
                PanelRendering.PreparePanel(panel, 800, 600, out _);
                Assert.Equal(paints, PanelRendering.s_PaintCount);

                tex.Reinitialize(32, 32);
                PanelRendering.PreparePanel(panel, 800, 600, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                paints = PanelRendering.s_PaintCount;

                Object.DestroyImmediate(tex);
                tex = null;
                PanelRendering.PreparePanel(panel, 800, 600, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
            }
            finally
            {
                if (tex != null) Object.DestroyImmediate(tex);
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        [Fact]
        public void DynamicRepaintReusesBuffersWithZeroSteadyStateAllocation()
        {
            var (settings, panel, box, _) = CreatePanel();
            try
            {
                float alpha = 0.25f;
                // Warm up both opacity states and GPU buffers.
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                box.style.opacity = alpha;
                panel.ValidateLayout();
                var gpu = PanelRendering.PreparePanel(panel, 400, 300, out _);
                var mesh = gpu.Mesh;
                var shaderInfo = gpu.ShaderInfo;
                var shaderPixels = gpu.ShaderInfoPixels;

                // Measure PreparePanel itself (Paint + UploadMesh + UploadShaderInfo) when a panel
                // repaints with changing opacity (forcing both mesh and ShaderInfo texture uploads).
                long alloc = 0;
                for (int i = 0; i < 8; i++)
                {
                    alpha = alpha < 0.5f ? 0.75f : 0.25f;
                    box.style.opacity = alpha;
                    panel.ValidateLayout();
                    EmptyAllocationContext();
                    long before = GC.GetAllocatedBytesForCurrentThread();
                    PanelRendering.PreparePanel(panel, 400, 300, out _);
                    alloc += GC.GetAllocatedBytesForCurrentThread() - before;
                }

                Assert.Same(mesh, gpu.Mesh);
                Assert.Same(shaderInfo, gpu.ShaderInfo);
                Assert.Same(shaderPixels, gpu.ShaderInfoPixels);
                Assert.Equal(0L, alloc);
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        [Fact]
        public void MultiplePanelsKeepIndependentCachedBatches()
        {
            var (s1, p1, box1, _) = CreatePanel();
            var (s2, p2, box2, _) = CreatePanel();
            try
            {
                box2.style.overflow = Overflow.Hidden;
                box2.style.borderTopLeftRadius = 8;
                p2.ValidateLayout();

                var g1 = PanelRendering.PreparePanel(p1, 400, 300, out _);
                var g2 = PanelRendering.PreparePanel(p2, 400, 300, out _);
                int b1 = g1.BatchCount;
                int b2 = g2.BatchCount;
                bool stencil1 = g1.UsesStencil;
                bool stencil2 = g2.UsesStencil;

                Assert.False(stencil1);
                Assert.True(stencil2);

                int paintsBefore = PanelRendering.s_PaintCount;
                var g1Again = PanelRendering.PreparePanel(p1, 400, 300, out _);
                var g2Again = PanelRendering.PreparePanel(p2, 400, 300, out _);
                Assert.Equal(paintsBefore, PanelRendering.s_PaintCount);
                Assert.Equal(b1, g1Again.BatchCount);
                Assert.Equal(b2, g2Again.BatchCount);
                Assert.False(g1Again.UsesStencil);
                Assert.True(g2Again.UsesStencil);
            }
            finally
            {
                s1.DisposePanel();
                s2.DisposePanel();
                Object.DestroyImmediate(s1);
                Object.DestroyImmediate(s2);
            }
        }

        [Fact]
        public void UnmeasuredReleaseStillCachesAndInvalidatesCleanly()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var (settings, panel, box, _) = CreatePanel();
                try
                {
                    PanelRendering.PreparePanel(panel, 400, 300, out var atlas);
                    Assert.Null(atlas);
                    int paints = PanelRendering.s_PaintCount;

                    PanelRendering.PreparePanel(panel, 400, 300, out _);
                    Assert.Equal(paints, PanelRendering.s_PaintCount);

                    box.style.backgroundColor = Color.green;
                    panel.ValidateLayout();
                    PanelRendering.PreparePanel(panel, 400, 300, out _);
                    Assert.Equal(paints + 1, PanelRendering.s_PaintCount);
                }
                finally
                {
                    settings.DisposePanel();
                    Object.DestroyImmediate(settings);
                }
            }
        }

        [Fact]
        public void ShaderInfoTailZeroesWhenOpacityCountShrinksWithinSamePageWidth()
        {
            var (settings, panel, box, _) = CreatePanel();
            try
            {
                var child = new VisualElement();
                child.style.width = 40;
                child.style.height = 40;
                child.style.backgroundColor = Color.white;
                child.style.opacity = 0.25f;
                box.style.opacity = 0.5f;
                box.Add(child);
                panel.ValidateLayout();

                var gpu = PanelRendering.PreparePanel(panel, 400, 300, out _);
                var (x1, y1) = UaShaderInfo.Texel(UaShaderInfo.OpacityPage(1), UaShaderInfo.InPage(1), 1);
                // box (id 1, opacity 0.5), label (id 2, inherited 0.5), child (id 3, 0.5 * 0.25 = 0.125).
                var (x3, y3) = UaShaderInfo.Texel(UaShaderInfo.OpacityPage(3), UaShaderInfo.InPage(3), 1);
                Assert.Equal(0.5f, gpu.ShaderInfo.GetPixel(x1, y1).a, 3);
                Assert.Equal(0.125f, gpu.ShaderInfo.GetPixel(x3, y3).a, 3);

                // Remove child: id 3 must be cleared back to default(Color).
                box.Remove(child);
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(0.5f, gpu.ShaderInfo.GetPixel(x1, y1).a, 3);
                Assert.Equal(default(Color), gpu.ShaderInfo.GetPixel(x3, y3));
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        [Fact]
        public void ResetDynamicAtlasInvalidatesCleanPanelAndMixedDirectAtlasTrackingUpgrades()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (settings, panel, box, _) = CreatePanel();
            var tex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
            try
            {
                box.style.backgroundImage = new StyleBackground(tex);
                panel.ValidateLayout();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                int paints = PanelRendering.s_PaintCount;

                // Clean frame does not repaint.
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints, PanelRendering.s_PaintCount);

                // ResetDynamicAtlas increments atlas generation -> next PreparePanel must repaint.
                panel.ResetDynamicAtlas();
                PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints + 1, PanelRendering.s_PaintCount);

                // UaPainter.TrackSampledTexture: if a texture is first tracked as atlased and later
                // also sampled directly, IsAtlasEntry must upgrade to false so resizes invalidate.
                var painter = new UaPainter();
                painter.TrackSampledTexture(tex, isAtlasEntry: true);
                Assert.Single(painter.SampledTextures);
                Assert.True(painter.SampledTextures[0].IsAtlasEntry);
                painter.TrackSampledTexture(tex, isAtlasEntry: false);
                Assert.Single(painter.SampledTextures);
                Assert.False(painter.SampledTextures[0].IsAtlasEntry);
            }
            finally
            {
                Object.DestroyImmediate(tex);
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        sealed class CountingImmediateElement : ImmediateModeElement
        {
            public int Calls;
            protected override void ImmediateRepaint() => Calls++;
        }

        [Fact]
        public void CleanPanelPreservesImmediateBatchAcrossCachedFrames()
        {
            var (settings, panel, _, _) = CreatePanel();
            try
            {
                var imm = new CountingImmediateElement();
                imm.style.width = 50;
                imm.style.height = 50;
                panel.visualTree.Add(imm);
                panel.ValidateLayout();

                var gpu1 = PanelRendering.PreparePanel(panel, 400, 300, out _);
                int paints = PanelRendering.s_PaintCount;
                bool hasImmediate = false;
                for (int i = 0; i < gpu1.BatchCount; i++)
                    if (gpu1.Batches[i].Immediate != null) { hasImmediate = true; gpu1.Batches[i].Immediate(); }
                Assert.True(hasImmediate);
                Assert.Equal(1, imm.Calls);

                // Second frame is clean (0 repaints), yet cached batches still preserve the Immediate callback.
                var gpu2 = PanelRendering.PreparePanel(panel, 400, 300, out _);
                Assert.Equal(paints, PanelRendering.s_PaintCount);
                for (int i = 0; i < gpu2.BatchCount; i++)
                    if (gpu2.Batches[i].Immediate != null) gpu2.Batches[i].Immediate();
                Assert.Equal(2, imm.Calls);
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
            }
        }

        [Fact]
        public void UpdatePanelsHandlesReentrancyAndExceptionCleanup()
        {
            var s1 = ScriptableObject.CreateInstance<PanelSettings>();
            var s2 = ScriptableObject.CreateInstance<PanelSettings>();
            try
            {
                s1.sortingOrder = 1;
                s2.sortingOrder = 2;
                var p1 = s1.panel;
                var p2 = s2.panel;
                int p2Calls = 0;
                bool reentered = false;

                p1.visualTree.schedule.Execute(() =>
                {
                    if (!reentered)
                    {
                        reentered = true;
                        UIElementsRuntimeUtility.UpdatePanels();
                    }
                });
                p2.visualTree.schedule.Execute(() => p2Calls++);

                UIElementsRuntimeUtility.UpdatePanels();
                Assert.True(reentered);
                Assert.Equal(1, p2Calls);

                // Exception during a panel's Update() must still reset the re-entrancy guard.
                bool threw = false;
                p1.visualTree.schedule.Execute(() =>
                {
                    if (!threw) { threw = true; throw new InvalidOperationException("boom"); }
                });
                Assert.Throws<InvalidOperationException>(() => UIElementsRuntimeUtility.UpdatePanels());

                int afterCalls = 0;
                p2.visualTree.schedule.Execute(() => afterCalls++);
                UIElementsRuntimeUtility.UpdatePanels();
                Assert.Equal(1, afterCalls);
            }
            finally
            {
                s1.DisposePanel();
                s2.DisposePanel();
                Object.DestroyImmediate(s1);
                Object.DestroyImmediate(s2);
            }
        }
    }
}
