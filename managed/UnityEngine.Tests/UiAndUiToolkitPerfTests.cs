using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.CompilerServices;
using System.Text;
using Unbound.Runtime;
using Unbound.UIElements;
using Unity.Properties;
using UnityEngine.UIElements;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    public sealed class UiAndUiToolkitPerfTests
    {
        readonly ITestOutputHelper m_Output;

        public UiAndUiToolkitPerfTests(ITestOutputHelper output) => m_Output = output;

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (double MsPerFrame, double BytesPerFrame) Measure(Action action, int warmup = 5, int iterations = 25)
        {
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            for (int i = 0; i < warmup; i++) action();
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            long start = Stopwatch.GetTimestamp();
            for (int i = 0; i < iterations; i++) action();
            long elapsed = Stopwatch.GetTimestamp() - start;
            long allocAfter = GC.GetAllocatedBytesForCurrentThread();
            double ms = elapsed * 1000.0 / Stopwatch.Frequency / iterations;
            double bytes = (double)(allocAfter - allocBefore) / iterations;
            return (ms, bytes);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static long MeasureAllocations(Action action)
        {
            // Finish pending collections and finalizers before warming so any unloaded
            // collectible load context flushes CoreCLR's shared type-cast cache ahead of
            // warmup rather than inside EmptyAllocationContext() right before measurement.
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            action();
            action();
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            action();
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        static (PanelSettings settings, BaseRuntimePanel panel, StyleSheet sheet, List<VisualElement> containers, List<VisualElement> leaves) Build2000ElementPanel()
        {
            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            var panel = settings.panel;
            var root = panel.visualTree;
            root.style.width = 1280;
            root.style.height = 720;
            root.style.flexDirection = FlexDirection.Row;
            root.style.flexWrap = Wrap.Wrap;

            var sheet = ScriptableObject.CreateInstance<StyleSheet>();
            new UssImporter("bench.uss").Import(
                sheet,
                ".card { width: 120px; height: 60px; margin: 2px; padding: 4px; background-color: rgb(30, 40, 60); border-width: 1px; border-color: rgb(80, 90, 110); }" +
                ".card:hover { background-color: rgb(50, 70, 100); }" +
                ".item { width: 100%; height: 10px; background-color: rgb(200, 210, 220); }" +
                ".item--accent { background-color: rgb(240, 180, 60); }" +
                ".card .item { margin-bottom: 1px; }");
            root.styleSheets.Add(sheet);

            var containers = new List<VisualElement>(400);
            var leaves = new List<VisualElement>(1600);
            // 400 containers * (1 container + 4 leaves) = 2000 elements
            for (int c = 0; c < 400; c++)
            {
                var card = new VisualElement { name = "card-" + c };
                card.AddToClassList("card");
                root.Add(card);
                containers.Add(card);
                for (int k = 0; k < 4; k++)
                {
                    var leaf = new VisualElement { name = "item-" + c + "-" + k };
                    leaf.AddToClassList("item");
                    if ((k & 1) == 1) leaf.AddToClassList("item--accent");
                    card.Add(leaf);
                    leaves.Add(leaf);
                }
            }

            panel.Update();
            panel.Repaint(null);
            PanelRendering.PreparePanel(panel, 1280, 720, out _);
            return (settings, panel, sheet, containers, leaves);
        }

        sealed class DummySource
        {
            [CreateProperty] public string Title { get; set; } = "Status OK";
            [CreateProperty] public float Alpha { get; set; } = 0.9f;
        }

        static (GameObject rootGo, Canvas canvas, List<CanvasRenderer> renderers, Mesh quad, Material mat, Shader shader) Build1000GraphicCanvas()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/UiPerf/Default\" { Properties { _MainTex (\"Tex\", 2D) = \"white\" {} } SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } } }");
            var mat = new Material(shader) { name = "BenchUIMat" };

            var quad = new Mesh { name = "BenchQuad" };
            quad.vertices = new[]
            {
                new Vector3(0, 0, 0), new Vector3(10, 0, 0),
                new Vector3(10, 10, 0), new Vector3(0, 10, 0),
            };
            quad.colors32 = new[]
            {
                new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255),
                new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255),
            };
            quad.uv = new[]
            {
                new Vector2(0, 0), new Vector2(1, 0),
                new Vector2(1, 1), new Vector2(0, 1),
            };
            quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };

            var rootGo = new GameObject("BenchCanvas", typeof(RectTransform), typeof(Canvas));
            var canvas = rootGo.GetComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            var groupGo = new GameObject("Group", typeof(RectTransform), typeof(CanvasGroup));
            groupGo.transform.SetParent(rootGo.transform, false);

            var renderers = new List<CanvasRenderer>(1000);
            for (int i = 0; i < 1000; i++)
            {
                var child = new GameObject("G" + i, typeof(RectTransform), typeof(CanvasRenderer));
                child.transform.SetParent(groupGo.transform, false);
                child.transform.localPosition = new Vector3((i % 50) * 12f, (i / 50) * 12f, 0f);
                var cr = child.GetComponent<CanvasRenderer>();
                cr.SetMesh(quad);
                cr.SetMaterial(mat, 0);
                cr.SetColor(Color.white);
                renderers.Add(cr);
            }

            CanvasSystem.DriveRootRects();
            CanvasSystem.SendWillRenderCanvases();
            CanvasSystem.UpdateDepths();
            var draws = new List<FrameBuilder.DrawItem>(1024);
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            return (rootGo, canvas, renderers, quad, mat, shader);
        }

        [Fact]
        public void SyntheticPerfBenchmark()
        {
            string outPath = Environment.GetEnvironmentVariable("PERF_SYNTH_OUT");
            if (string.IsNullOrEmpty(outPath)) return;

            var sb = new StringBuilder();
            sb.AppendLine("=== SYNTHETIC BENCHMARK ===");

            // 1. 2000-element UIElements panel
            var (settings, panel, sheet, containers, leaves) = Build2000ElementPanel();
            try
            {
                var (cleanMs, cleanB) = Measure(() =>
                {
                    panel.Update();
                    panel.Repaint(null);
                    PanelRendering.PreparePanel(panel, 1280, 720, out _);
                }, warmup: 5, iterations: 40);
                sb.AppendLine($"UITK_2000_clean          : {cleanMs,8:F4} ms/f | {cleanB,10:F1} B/f");

                int toggle = 0;
                double pMutMs = 0, pUpdMs = 0, pRepMs = 0, pPrepMs = 0;
                long pMutB = 0, pUpdB = 0, pRepB = 0, pPrepB = 0;
                var (partialMs, partialB) = Measure(() =>
                {
                    toggle++;
                    long t0 = Stopwatch.GetTimestamp(), b0 = GC.GetAllocatedBytesForCurrentThread();
                    // Mutate 10 leaves (inline color/opacity) + 1 parent container (inline opacity, 4 children)
                    for (int i = 0; i < 10; i++)
                    {
                        var leaf = leaves[(toggle * 10 + i) % leaves.Count];
                        leaf.style.backgroundColor = (toggle & 1) == 0 ? Color.red : Color.blue;
                    }
                    containers[toggle % containers.Count].style.opacity = (toggle & 1) == 0 ? 0.8f : 1.0f;
                    long t1 = Stopwatch.GetTimestamp(), b1 = GC.GetAllocatedBytesForCurrentThread();
                    panel.Update();
                    long t2 = Stopwatch.GetTimestamp(), b2 = GC.GetAllocatedBytesForCurrentThread();
                    panel.Repaint(null);
                    long t3 = Stopwatch.GetTimestamp(), b3 = GC.GetAllocatedBytesForCurrentThread();
                    PanelRendering.PreparePanel(panel, 1280, 720, out _);
                    long t4 = Stopwatch.GetTimestamp(), b4 = GC.GetAllocatedBytesForCurrentThread();
                    pMutMs += (t1 - t0) * 1000.0 / Stopwatch.Frequency; pMutB += b1 - b0;
                    pUpdMs += (t2 - t1) * 1000.0 / Stopwatch.Frequency; pUpdB += b2 - b1;
                    pRepMs += (t3 - t2) * 1000.0 / Stopwatch.Frequency; pRepB += b3 - b2;
                    pPrepMs += (t4 - t3) * 1000.0 / Stopwatch.Frequency; pPrepB += b4 - b3;
                }, warmup: 5, iterations: 25);
                sb.AppendLine($"UITK_2000_partial_dirty  : {partialMs,8:F4} ms/f | {partialB,10:F1} B/f");
                sb.AppendLine($"  breakdown (incl warmup): mut={pMutMs/30:F3}ms/{pMutB/30}B upd={pUpdMs/30:F3}ms/{pUpdB/30}B rep={pRepMs/30:F3}ms/{pRepB/30}B prep={pPrepMs/30:F3}ms/{pPrepB/30}B");

                double fUpdMs = 0, fPrepMs = 0;
                long fUpdB = 0, fPrepB = 0;
                var (fullMs, fullB) = Measure(() =>
                {
                    panel.visualTree.IncrementVersion(VersionChangeType.StyleSheet);
                    long t0 = Stopwatch.GetTimestamp(), b0 = GC.GetAllocatedBytesForCurrentThread();
                    panel.Update();
                    panel.Repaint(null);
                    long t1 = Stopwatch.GetTimestamp(), b1 = GC.GetAllocatedBytesForCurrentThread();
                    PanelRendering.PreparePanel(panel, 1280, 720, out _);
                    long t2 = Stopwatch.GetTimestamp(), b2 = GC.GetAllocatedBytesForCurrentThread();
                    fUpdMs += (t1 - t0) * 1000.0 / Stopwatch.Frequency; fUpdB += b1 - b0;
                    fPrepMs += (t2 - t1) * 1000.0 / Stopwatch.Frequency; fPrepB += b2 - b1;
                }, warmup: 3, iterations: 10);
                sb.AppendLine($"UITK_2000_full_dirty     : {fullMs,8:F4} ms/f | {fullB,10:F1} B/f");
                sb.AppendLine($"  breakdown (incl warmup): upd={fUpdMs/13:F3}ms/{fUpdB/13}B prep={fPrepMs/13:F3}ms/{fPrepB/13}B");

                // Add 50 null-source DataBindings (like hidden UXML panels) + measure clean tick
                for (int i = 0; i < 50; i++)
                {
                    leaves[i].SetBinding("style.opacity", new DataBinding
                    {
                        dataSourcePath = new PropertyPath(nameof(DummySource.Alpha)),
                        bindingMode = BindingMode.ToTarget,
                    });
                }
                settings.bindingLogLevel = BindingLogLevel.None;
                var (bindNullMs, bindNullB) = Measure(() =>
                {
                    panel.Update();
                    panel.Repaint(null);
                    PanelRendering.PreparePanel(panel, 1280, 720, out _);
                }, warmup: 5, iterations: 40);
                sb.AppendLine($"UITK_2000_50nullbind     : {bindNullMs,8:F4} ms/f | {bindNullB,10:F1} B/f");
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(sheet);
            }

            // 2. 1000-graphic uGUI Canvas
            var (rootGo, canvas, renderers, quad, mat, shader) = Build1000GraphicCanvas();
            try
            {
                var draws = new List<FrameBuilder.DrawItem>(1024);
                double uDriveMs = 0, uDepthMs = 0, uCollectMs = 0;
                long uDriveB = 0, uDepthB = 0, uCollectB = 0;
                var (uguiCleanMs, uguiCleanB) = Measure(() =>
                {
                    draws.Clear();
                    long t0 = Stopwatch.GetTimestamp(), b0 = GC.GetAllocatedBytesForCurrentThread();
                    CanvasSystem.DriveRootRects();
                    long t1 = Stopwatch.GetTimestamp(), b1 = GC.GetAllocatedBytesForCurrentThread();
                    CanvasSystem.SendWillRenderCanvases();
                    CanvasSystem.UpdateDepths();
                    long t2 = Stopwatch.GetTimestamp(), b2 = GC.GetAllocatedBytesForCurrentThread();
                    CanvasSystem.Instance.CollectOverlayDraws(draws);
                    long t3 = Stopwatch.GetTimestamp(), b3 = GC.GetAllocatedBytesForCurrentThread();
                    uDriveMs += (t1 - t0) * 1000.0 / Stopwatch.Frequency; uDriveB += b1 - b0;
                    uDepthMs += (t2 - t1) * 1000.0 / Stopwatch.Frequency; uDepthB += b2 - b1;
                    uCollectMs += (t3 - t2) * 1000.0 / Stopwatch.Frequency; uCollectB += b3 - b2;
                }, warmup: 5, iterations: 40);
                sb.AppendLine($"uGUI_1000_clean          : {uguiCleanMs,8:F4} ms/f | {uguiCleanB,10:F1} B/f (draws={draws.Count})");
                sb.AppendLine($"  breakdown (incl warmup): drive={uDriveMs/45:F4}ms/{uDriveB/45}B depth={uDepthMs/45:F4}ms/{uDepthB/45}B collect={uCollectMs/45:F4}ms/{uCollectB/45}B");

                int step = 0;
                var (uguiPartialMs, uguiPartialB) = Measure(() =>
                {
                    step++;
                    for (int i = 0; i < 10; i++)
                    {
                        var cr = renderers[(step * 10 + i) % renderers.Count];
                        cr.SetColor((step & 1) == 0 ? new Color(1, 0.9f, 0.9f, 1) : Color.white);
                        if (i == 0) cr.SetMesh(quad);
                    }
                    draws.Clear();
                    CanvasSystem.DriveRootRects();
                    CanvasSystem.SendWillRenderCanvases();
                    CanvasSystem.UpdateDepths();
                    CanvasSystem.Instance.CollectOverlayDraws(draws);
                }, warmup: 5, iterations: 25);
                sb.AppendLine($"uGUI_1000_partial_dirty  : {uguiPartialMs,8:F4} ms/f | {uguiPartialB,10:F1} B/f (draws={draws.Count})");
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
                Object.DestroyImmediate(quad);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
            }

            string result = sb.ToString();
            File.WriteAllText(outPath, result);
            m_Output.WriteLine(result);
        }

        [Fact]
        public void UiElements_CleanSteadyTick_ZeroAllocations()
        {
            var (settings, panel, sheet, _, leaves) = Build2000ElementPanel();
            try
            {
                // Attach 50 null-source DataBindings to verify cached failure avoids per-frame string churn.
                for (int i = 0; i < 50; i++)
                {
                    leaves[i].SetBinding("style.opacity", new DataBinding
                    {
                        dataSourcePath = new PropertyPath(nameof(DummySource.Alpha)),
                        bindingMode = BindingMode.ToTarget,
                    });
                }
                settings.bindingLogLevel = BindingLogLevel.None;

                // Warm up steady state.
                for (int i = 0; i < 3; i++)
                {
                    panel.Update();
                    panel.Repaint(null);
                    PanelRendering.PreparePanel(panel, 1280, 720, out _);
                }

                long alloc = MeasureAllocations(() =>
                {
                    for (int i = 0; i < 10; i++)
                    {
                        panel.Update();
                        panel.Repaint(null);
                        PanelRendering.PreparePanel(panel, 1280, 720, out _);
                    }
                });
                Assert.Equal(0L, alloc);
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(sheet);
            }
        }

        [Fact]
        public void UiElements_FullRestylePass_ZeroAllocations()
        {
            var (settings, panel, sheet, _, _) = Build2000ElementPanel();
            try
            {
                // Warm up style pools and caches.
                for (int i = 0; i < 3; i++)
                {
                    panel.visualTree.IncrementVersion(VersionChangeType.StyleSheet);
                    panel.Update();
                }

                long alloc = MeasureAllocations(() =>
                {
                    panel.visualTree.IncrementVersion(VersionChangeType.StyleSheet);
                    panel.Update();
                });
                Assert.Equal(0L, alloc);
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(sheet);
            }
        }

        [Fact]
        public void UiElements_InlineStyleInheritanceBindingAndTransition_InvalidateCorrectly()
        {
            long clock = 0;
            var clockProp = typeof(Panel).GetProperty("TimeSinceStartup", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public);
            var savedClock = clockProp.GetValue(null);
            PanelSettings settings = null;
            StyleSheet sheet = null;
            try
            {
                Panel.TimeSinceStartup = () => clock;
                settings = ScriptableObject.CreateInstance<PanelSettings>();
                sheet = ScriptableObject.CreateInstance<StyleSheet>();
                var panel = settings.panel;
                var root = panel.visualTree;
                root.style.width = 400;
                root.style.height = 300;
                new UssImporter("invalidation.uss").Import(
                    sheet,
                    ":root { --accent: rgb(10, 20, 30); }" +
                    ".parent.active .child { background-color: rgb(200, 100, 50); }" +
                    ".var-user { background-color: var(--accent); }" +
                    ".alt { --accent: rgb(50, 150, 250); }");
                root.styleSheets.Add(sheet);

                var parent = new VisualElement();
                parent.AddToClassList("parent");
                var child = new VisualElement();
                child.AddToClassList("child");
                child.style.width = 50;
                child.style.height = 20;
                var grandChild = new VisualElement();
                child.Add(grandChild);
                parent.Add(child);

                var varUser = new VisualElement();
                varUser.AddToClassList("var-user");
                parent.Add(varUser);

                var bound = new VisualElement();
                bound.SetBinding("style.opacity", new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(DummySource.Alpha)),
                    bindingMode = BindingMode.ToTarget,
                });
                root.Add(parent);
                root.Add(bound);
                settings.bindingLogLevel = BindingLogLevel.None;

                void Tick(long ms)
                {
                    clock = ms;
                    panel.Update();
                    panel.Repaint(null);
                    PanelRendering.PreparePanel(panel, 400, 300, out _);
                }

                Tick(0);
                int paintsBefore = PanelRendering.s_PaintCount;

                // 1. Clean tick does not repaint.
                Tick(16);
                Assert.Equal(paintsBefore, PanelRendering.s_PaintCount);

                // 2. Non-inherited inline style updates resolvedStyle, layout, and repaints.
                child.style.backgroundColor = Color.green;
                child.style.width = 120;
                Assert.Equal(Color.green, child.resolvedStyle.backgroundColor);
                Tick(32);
                Assert.Equal(paintsBefore + 1, PanelRendering.s_PaintCount);
                Assert.Equal(120f, child.layout.width, 2);

                // 3. Inherited inline style (color & fontSize including percent -> px) cascades to descendants.
                parent.style.color = Color.red;
                parent.style.fontSize = Length.Percent(50);
                Tick(48);
                Assert.Equal(Color.red, child.resolvedStyle.color);
                Assert.Equal(Color.red, grandChild.resolvedStyle.color);
                Assert.Equal(50f, parent.resolvedStyle.fontSize, 2);
                Assert.Equal(25f, child.resolvedStyle.fontSize, 2);

                parent.style.fontSize = 16;
                Tick(64);
                Assert.Equal(16f, child.resolvedStyle.fontSize, 2);
                Assert.Equal(16f, grandChild.resolvedStyle.fontSize, 2);

                // 4. Class toggle cascades selector and custom USS variable changes to descendants.
                child.style.backgroundColor = StyleKeyword.Null;
                parent.AddToClassList("active");
                parent.AddToClassList("alt");
                Tick(80);
                Assert.Equal(new Color(200f / 255f, 100f / 255f, 50f / 255f, 1f), child.resolvedStyle.backgroundColor);
                Assert.Equal(new Color(50f / 255f, 150f / 255f, 250f / 255f, 1f), varUser.resolvedStyle.backgroundColor);

                // 5. Null-source DataBinding applies once a source is attached.
                Assert.Equal(1f, bound.resolvedStyle.opacity, 3);
                var src = new DummySource { Alpha = 0.4f };
                bound.dataSource = src;
                Tick(96);
                Assert.Equal(0.4f, bound.resolvedStyle.opacity, 3);
                src.Alpha = 0.75f;
                Tick(112);
                Assert.Equal(0.75f, bound.resolvedStyle.opacity, 3);

                // 6. Lazy StyleTransitions initializes and interpolates when a positive duration is added later.
                var animated = new VisualElement();
                animated.style.opacity = 1f;
                root.Add(animated);
                Tick(128);
                animated.style.transitionProperty = new List<StylePropertyName> { new StylePropertyName("opacity") };
                animated.style.transitionDuration = new List<TimeValue> { new TimeValue(200, TimeUnit.Millisecond) };
                animated.style.transitionTimingFunction = new List<EasingFunction> { new EasingFunction(EasingMode.Linear) };
                Tick(128);
                animated.style.opacity = 0f;
                Tick(128);
                Tick(228);
                Assert.InRange(animated.resolvedStyle.opacity, 0.45f, 0.55f);
                Tick(360);
                Assert.Equal(0f, animated.resolvedStyle.opacity, 3);
            }
            finally
            {
                clockProp.SetValue(null, savedClock);
                settings?.DisposePanel();
                if (settings != null) Object.DestroyImmediate(settings);
                if (sheet != null) Object.DestroyImmediate(sheet);
            }
        }

        [Fact]
        public void Canvas_CleanSteadyTick_ZeroAllocations()
        {
            var (rootGo, _, _, quad, mat, shader) = Build1000GraphicCanvas();
            try
            {
                var draws = new List<FrameBuilder.DrawItem>(1024);
                // Warm up steady state.
                for (int i = 0; i < 3; i++)
                {
                    draws.Clear();
                    CanvasSystem.DriveRootRects();
                    CanvasSystem.SendWillRenderCanvases();
                    CanvasSystem.UpdateDepths();
                    CanvasSystem.Instance.CollectOverlayDraws(draws);
                }
                Assert.Equal(1000, draws.Count);

                long alloc = MeasureAllocations(() =>
                {
                    for (int i = 0; i < 10; i++)
                    {
                        draws.Clear();
                        CanvasSystem.DriveRootRects();
                        CanvasSystem.SendWillRenderCanvases();
                        CanvasSystem.UpdateDepths();
                        CanvasSystem.Instance.CollectOverlayDraws(draws);
                    }
                });
                Assert.Equal(0L, alloc);
                byte[] control = null;
                Assert.True(MeasureAllocations(() => control = new byte[64]) >= 64);
                GC.KeepAlive(control);
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
                Object.DestroyImmediate(quad);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void Canvas_DirtyInvalidationAndParityControls_PropagateCorrectly()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/UiPerf/Invalidation\" { Properties { _MainTex (\"Tex\", 2D) = \"white\" {} } SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } } }");
            var mat = new Material(shader) { name = "InvalidationMat" };
            var opaqueMesh = new Mesh { name = "OpaqueQuad" };
            opaqueMesh.vertices = new[] { new Vector3(0, 0, 0), new Vector3(10, 0, 0), new Vector3(10, 10, 0), new Vector3(0, 10, 0) };
            opaqueMesh.colors32 = new[] { new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255) };
            opaqueMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };

            var transparentMesh = new Mesh { name = "TransparentQuad" };
            transparentMesh.vertices = opaqueMesh.vertices;
            transparentMesh.colors32 = new[] { new Color32(255, 255, 255, 0), new Color32(255, 255, 255, 0), new Color32(255, 255, 255, 0), new Color32(255, 255, 255, 0) };
            transparentMesh.triangles = opaqueMesh.triangles;

            var alphaTex = new Texture2D(4, 4, TextureFormat.Alpha8, false);

            var rootGo = new GameObject("RootCanvas", typeof(RectTransform), typeof(Canvas), typeof(CanvasGroup));
            rootGo.GetComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
            var parentGroup = rootGo.GetComponent<CanvasGroup>();
            var childGo = new GameObject("Child", typeof(RectTransform), typeof(CanvasGroup), typeof(CanvasRenderer));
            childGo.transform.SetParent(rootGo.transform, false);
            var childGroup = childGo.GetComponent<CanvasGroup>();
            var cr = childGo.GetComponent<CanvasRenderer>();
            cr.SetMesh(opaqueMesh);
            cr.SetMaterial(mat, 0);

            var disabledNestedGo = new GameObject("DisabledNested", typeof(RectTransform), typeof(Canvas));
            disabledNestedGo.transform.SetParent(rootGo.transform, false);
            var nestedCanvas = disabledNestedGo.GetComponent<Canvas>();
            var nestedChildGo = new GameObject("NestedChild", typeof(RectTransform), typeof(CanvasRenderer));
            nestedChildGo.transform.SetParent(disabledNestedGo.transform, false);
            var nestedCr = nestedChildGo.GetComponent<CanvasRenderer>();
            nestedCr.SetMesh(opaqueMesh);
            nestedCr.SetMaterial(mat, 0);

            try
            {
                var draws = new List<FrameBuilder.DrawItem>();
                void Collect()
                {
                    draws.Clear();
                    CanvasSystem.DriveRootRects();
                    CanvasSystem.UpdateDepths();
                    CanvasSystem.Instance.CollectOverlayDraws(draws);
                }

                // 1. Disabled nested canvas hides its subtree in BOTH UpdateDepths and CollectOverlayDraws even when only 1 canvas is active.
                nestedCanvas.enabled = false;
                Collect();
                Assert.Single(draws);
                Assert.Equal(0, cr.absoluteDepth);
                Assert.Equal(-1, nestedCr.absoluteDepth);
                Assert.Same(mat, draws[0].Material);
                Assert.False(mat.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));

                // 2. Enabling rect clipping switches to private clipped material without mutating source material.
                cr.EnableRectClipping(new Rect(0, 0, 50, 50));
                Collect();
                Assert.Single(draws);
                Assert.NotSame(mat, draws[0].Material);
                Assert.True(draws[0].Material.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));
                Assert.False(mat.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));

                // Disabling rect clipping returns to direct source material.
                cr.DisableRectClipping();
                Collect();
                Assert.Single(draws);
                Assert.Same(mat, draws[0].Material);

                // 3. Cached IsMeshAllTransparent invalidates cleanly across SetMesh calls.
                cr.cullTransparentMesh = true;
                cr.SetMesh(transparentMesh);
                Collect();
                Assert.Empty(draws);

                cr.SetMesh(opaqueMesh);
                Collect();
                Assert.Single(draws);

                // 4. CanvasGroup top-down alpha and ignoreParentGroups match Unity semantics.
                parentGroup.alpha = 0f;
                childGroup.ignoreParentGroups = false;
                Collect();
                Assert.Empty(draws);

                childGroup.alpha = 0.5f;
                childGroup.ignoreParentGroups = true;
                Collect();
                Assert.Single(draws);
                Assert.Equal(0.5f, cr.GetInheritedAlpha(), 3);

                // 5. AlphaTexture refcount and DrawProperties _AlphaTex tracking propagate and clear cleanly.
                int alphaTexProp = Shader.PropertyToID("_AlphaTex");
                cr.SetAlphaTexture(alphaTex);
                Collect();
                Assert.Single(draws);
                Assert.True(draws[0].Properties.TryGetValue(alphaTexProp, out var boundAlphaTex));
                Assert.Same(alphaTex, boundAlphaTex);

                cr.SetAlphaTexture(null);
                Collect();
                Assert.Single(draws);
                Assert.False(draws[0].Properties.ContainsKey(alphaTexProp));
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
                Object.DestroyImmediate(alphaTex);
                Object.DestroyImmediate(opaqueMesh);
                Object.DestroyImmediate(transparentMesh);
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void Canvas_VertexStreamAndBoundsHelpers_ZeroAllocations()
        {
            var verts = new List<UIVertex>(4);
            for (int i = 0; i < 4; i++)
            {
                var v = UIVertex.simpleVert;
                v.position = new Vector3(i, i * 2, 0);
                verts.Add(v);
            }
            var pos = new List<Vector3>(4);
            var col = new List<Color32>(4);
            var uv0 = new List<Vector4>(4);
            var uv1 = new List<Vector4>(4);
            var norm = new List<Vector3>(4);
            var tan = new List<Vector4>(4);
            var idx = new List<int>(4);
            var outVerts = new List<UIVertex>(4);

            var rootGo = new GameObject("BoundsRoot", typeof(RectTransform));
            var childGo = new GameObject("BoundsChild", typeof(RectTransform));
            childGo.transform.SetParent(rootGo.transform, false);
            var childRt = childGo.GetComponent<RectTransform>();
            childRt.sizeDelta = new Vector2(40, 20);

            try
            {
                // Warm up scratch buffers.
                CanvasRenderer.SplitUIVertexStreams(verts, pos, col, uv0, uv1, norm, tan, idx);
                CanvasRenderer.CreateUIVertexStream(outVerts, pos, col, uv0, uv1, norm, tan, idx);
                CanvasRenderer.AddUIVertexStream(verts, pos, col, uv0, uv1, norm, tan);
                var bounds = RectTransformUtility.CalculateRelativeRectTransformBounds(rootGo.transform, childGo.transform);
                Assert.Equal(40f, bounds.size.x, 2);
                Assert.Equal(20f, bounds.size.y, 2);
                Assert.Equal(4, outVerts.Count);

                long alloc = MeasureAllocations(() =>
                {
                    CanvasRenderer.SplitUIVertexStreams(verts, pos, col, uv0, uv1, norm, tan, idx);
                    CanvasRenderer.CreateUIVertexStream(outVerts, pos, col, uv0, uv1, norm, tan, idx);
                    CanvasRenderer.AddUIVertexStream(verts, pos, col, uv0, uv1, norm, tan);
                    RectTransformUtility.CalculateRelativeRectTransformBounds(rootGo.transform, childGo.transform);
                });
                Assert.Equal(0L, alloc);
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
            }
        }

        sealed class ObservingLabel : Label
        {
            internal int ResolvedCalls;
            internal float LastObservedFontSize;
            internal Font LastObservedFont;

            internal override void OnUaStyleResolved(ComputedValues previous, ComputedValues current)
            {
                ResolvedCalls++;
                LastObservedFontSize = current.fontSize.value;
                LastObservedFont = current.unityFont;
                base.OnUaStyleResolved(previous, current);
            }
        }

        [Fact]
        public void UiElements_CustomStyleResolvedInlineWrite_DoesNotCorruptPooledComputedValues()
        {
            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            var sheet = ScriptableObject.CreateInstance<StyleSheet>();
            var font = new Font("CustomStyleTestFont");
            try
            {
                var panel = settings.panel;
                var root = panel.visualTree;
                root.style.width = 400;
                root.style.height = 200;
                new UssImporter("custom-inline.uss").Import(
                    sheet,
                    ".custom { --badge-alpha: 0.6; font-size: 24px; }");
                root.styleSheets.Add(sheet);

                var label = new ObservingLabel { text = "Hello" };
                label.AddToClassList("custom");
                label.style.unityFont = font;
                int callbackCount = 0;
                label.RegisterCallback<CustomStyleResolvedEvent>(evt =>
                {
                    callbackCount++;
                    // Writing an inline style inside CustomStyleResolvedEvent clones and returns
                    // the previous ComputedValues to the pool; OnUaStyleResolved must have already
                    // observed the intact ComputedValues (not wiped pooled state).
                    label.style.opacity = 0.6f;
                    label.style.backgroundColor = Color.yellow;
                });
                root.Add(label);

                panel.Update();
                Assert.True(callbackCount >= 1);
                Assert.True(label.ResolvedCalls >= 1);
                Assert.Equal(24f, label.LastObservedFontSize, 2);
                Assert.Same(font, label.LastObservedFont);
                Assert.Equal(0.6f, label.resolvedStyle.opacity, 3);
                Assert.Equal(Color.yellow, label.resolvedStyle.backgroundColor);

                // Shared initial transition lists exposed via IResolvedStyle must be read-only.
                var plain = new VisualElement();
                root.Add(plain);
                panel.Update();
                Assert.False(plain.resolvedStyle.transitionDuration is List<TimeValue>);
                Assert.False(plain.resolvedStyle.transitionDelay is List<TimeValue>);
                Assert.False(plain.resolvedStyle.transitionProperty is List<StylePropertyName>);
                Assert.False(plain.resolvedStyle.transitionTimingFunction is List<EasingFunction>);
                if (plain.resolvedStyle.transitionDuration is IList<TimeValue> ro)
                    Assert.Throws<NotSupportedException>(() => ro[0] = new TimeValue(5f));
            }
            finally
            {
                settings.DisposePanel();
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(sheet);
                Object.DestroyImmediate(font);
            }
        }

        [Fact]
        public void Canvas_CalculateRelativeRectTransformBounds_WorksOnInactiveHierarchies()
        {
            var rootGo = new GameObject("InactiveRoot", typeof(RectTransform));
            var rootRt = rootGo.GetComponent<RectTransform>();
            rootRt.sizeDelta = new Vector2(10, 10);

            var activeChildGo = new GameObject("ActiveChild", typeof(RectTransform));
            activeChildGo.transform.SetParent(rootGo.transform, false);
            var activeChildRt = activeChildGo.GetComponent<RectTransform>();
            activeChildRt.sizeDelta = new Vector2(80, 40);

            var inactiveChildGo = new GameObject("InactiveChild", typeof(RectTransform));
            inactiveChildGo.transform.SetParent(rootGo.transform, false);
            var inactiveChildRt = inactiveChildGo.GetComponent<RectTransform>();
            inactiveChildRt.sizeDelta = new Vector2(500, 500);
            inactiveChildGo.SetActive(false);

            // Deactivate the root itself: like Unity's GetComponentsInChildren(false), measuring an
            // inactive root still measures the root and its locally-active children, while skipping
            // locally-inactive children.
            rootGo.SetActive(false);

            try
            {
                var bounds = RectTransformUtility.CalculateRelativeRectTransformBounds(rootGo.transform, rootGo.transform);
                Assert.Equal(80f, bounds.size.x, 2);
                Assert.Equal(40f, bounds.size.y, 2);
            }
            finally
            {
                Object.DestroyImmediate(rootGo);
            }
        }
    }
}
