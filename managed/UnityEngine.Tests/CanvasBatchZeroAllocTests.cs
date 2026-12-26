using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Deterministic benchmarks, allocation regression guards, and Unity 6000.0.71f1 parity tests
    /// for UGUI Canvas batching, draw caching, clipping properties, and incremental updates.
    /// </summary>
    [Collection("Frames")]
    public sealed class CanvasBatchZeroAllocTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;

        static readonly int s_ClipRectId = Shader.PropertyToID("_ClipRect");
        static readonly int s_SoftnessXId = Shader.PropertyToID("_UIMaskSoftnessX");
        static readonly int s_GammaId = Shader.PropertyToID("_UIVertexColorAlwaysGammaSpace");
        static readonly int s_AlphaTexId = Shader.PropertyToID("_AlphaTex");
        static readonly int s_SampleAddId = Shader.PropertyToID("_TextureSampleAdd");

        public CanvasBatchZeroAllocTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedVersion = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i], true);
            m_Owned.Clear();
            ProjectInfo.UnityVersion = m_SavedVersion;
            CanvasSystem.UpdateDepths();
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static double TicksToMs(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;

        Mesh CreateQuadMesh(int quads, float w, float h, bool includeColors = true, float offsetX = 0f)
        {
            int vc = quads * 4;
            int ic = quads * 6;
            var verts = new Vector3[vc];
            var uvs = new Vector2[vc];
            var tris = new int[ic];
            var cols = includeColors ? new Color32[vc] : null;
            for (int q = 0; q < quads; q++)
            {
                float x0 = offsetX + q * (w / quads);
                float x1 = x0 + (w / quads) * 0.9f;
                int v = q * 4;
                verts[v + 0] = new Vector3(x0, 0f, 0f);
                verts[v + 1] = new Vector3(x1, 0f, 0f);
                verts[v + 2] = new Vector3(x1, h, 0f);
                verts[v + 3] = new Vector3(x0, h, 0f);
                uvs[v + 0] = new Vector2(0f, 0f);
                uvs[v + 1] = new Vector2(1f, 0f);
                uvs[v + 2] = new Vector2(1f, 1f);
                uvs[v + 3] = new Vector2(0f, 1f);
                if (cols != null)
                {
                    var c = new Color32(230, 240, 255, 255);
                    cols[v + 0] = cols[v + 1] = cols[v + 2] = cols[v + 3] = c;
                }
                int t = q * 6;
                tris[t + 0] = v; tris[t + 1] = v + 1; tris[t + 2] = v + 2;
                tris[t + 3] = v; tris[t + 4] = v + 2; tris[t + 5] = v + 3;
            }
            var m = Track(new Mesh { name = includeColors ? "UiQuadColor" : "UiQuadNoColor", vertices = verts, uv = uvs });
            if (cols != null) m.colors32 = cols;
            m.SetTriangles(tris, 0);
            m.RecalculateBounds();
            return m;
        }

        Material CreateUiMaterial(string suffix, int queue = 3000)
        {
            var shader = Track(ShaderUtil.CreateShaderAsset(
                $"Shader \"Tests/CanvasBatchZeroAlloc/{suffix}\" {{ Properties {{ _MainTex (\"Tex\", 2D) = \"white\" {{}} }} SubShader {{ Tags {{ \"Queue\"=\"Transparent\" }} Pass {{ }} }} }}"));
            return Track(new Material(shader) { name = "Mat_" + suffix, renderQueue = queue, m_Handle = 9800UL + (ulong)m_Owned.Count, m_Dirty = false });
        }

        static FrameBuilder.CameraContext MakeCamCtx(Camera cam) => new FrameBuilder.CameraContext
        {
            Camera = cam,
            Position = cam.transform.position,
            Forward = cam.transform.forward,
            View = cam.worldToCameraMatrix,
            Projection = cam.projectionMatrix,
            CullingMask = cam.cullingMask,
            CanvasCopies = 1,
        };

        [MethodImpl(MethodImplOptions.NoInlining)]
        static (double MsPerFrame, double BytesPerFrame, long TotalBytes) MeasureLoop(Action<int> step, int warmup, int iterations)
        {
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            for (int i = 0; i < warmup; i++) step(i);
            EmptyAllocationContext();
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();
            long t0 = Stopwatch.GetTimestamp();
            for (int i = 0; i < iterations; i++) step(warmup + i);
            long elapsed = Stopwatch.GetTimestamp() - t0;
            long totalBytes = GC.GetAllocatedBytesForCurrentThread() - allocBefore;
            return (TicksToMs(elapsed) / iterations, (double)totalBytes / iterations, totalBytes);
        }

        sealed class GroupChangeRecorder : MonoBehaviour
        {
            public int Count;
            void OnCanvasGroupChanged() => Count++;
        }

        [Fact]
        public void Benchmark_MultiCanvasHud_SteadyAndDynamicUpdates()
        {
            const int Warmup = 10;
            const int Iters = 100;

            var mat = CreateUiMaterial("BenchMulti");
            var quadColor = CreateQuadMesh(1, 64f, 24f, includeColors: true);
            var quadNoColorA = CreateQuadMesh(8, 120f, 20f, includeColors: false, offsetX: 0f);
            var quadNoColorB = CreateQuadMesh(8, 120f, 20f, includeColors: false, offsetX: 2f);
            var tex = Track(new Texture2D(4, 4));

            var mainCamGo = Track(new GameObject("MainCam"));
            var mainCam = mainCamGo.AddComponent<Camera>();
            mainCam.transform.position = new Vector3(0f, 0f, -10f);
            mainCam.nearClipPlane = 0.3f;
            mainCam.farClipPlane = 200f;

            var uiCamGo = Track(new GameObject("UiCam"));
            var uiCam = uiCamGo.AddComponent<Camera>();
            uiCam.transform.position = new Vector3(0f, 0f, -10f);
            uiCam.nearClipPlane = 0.3f;
            uiCam.farClipPlane = 200f;

            // Canvas 1: Static HUD Overlay (120 renderers)
            var staticGo = Track(new GameObject("StaticHudCanvas", typeof(RectTransform)));
            var staticCanvas = staticGo.AddComponent<Canvas>();
            staticCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            staticCanvas.sortingOrder = 0;
            var staticGroup = staticGo.AddComponent<CanvasGroup>();

            for (int i = 0; i < 120; i++)
            {
                var go = new GameObject($"Static_{i:D3}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(staticCanvas.transform, false);
                ((RectTransform)go.transform).anchoredPosition = new Vector2((i % 15) * 32f, (i / 15) * 28f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
                cr.SetColor(Color.white);
            }

            // Canvas 2: Dynamic HUD Overlay (40 renderers: 10 updating per frame)
            var dynGo = Track(new GameObject("DynamicHudCanvas", typeof(RectTransform)));
            var dynCanvas = dynGo.AddComponent<Canvas>();
            dynCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            dynCanvas.sortingOrder = 5;

            var dynCrs = new CanvasRenderer[40];
            var dynRts = new RectTransform[40];
            for (int i = 0; i < 40; i++)
            {
                var go = new GameObject($"Dyn_{i:D2}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(dynCanvas.transform, false);
                var rt = (RectTransform)go.transform;
                rt.anchoredPosition = new Vector2((i % 10) * 40f, (i / 10) * 30f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(i < 10 ? quadNoColorA : quadColor);
                cr.SetMaterial(mat, tex);
                cr.SetColor(Color.white);
                dynCrs[i] = cr;
                dynRts[i] = rt;
            }

            // Canvas 3: Clipped Scroll List Overlay (50 renderers with RectClipping)
            var scrollGo = Track(new GameObject("ScrollCanvas", typeof(RectTransform)));
            var scrollCanvas = scrollGo.AddComponent<Canvas>();
            scrollCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            scrollCanvas.sortingOrder = 10;

            var scrollCrs = new CanvasRenderer[50];
            for (int i = 0; i < 50; i++)
            {
                var go = new GameObject($"ScrollItem_{i:D2}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(scrollCanvas.transform, false);
                ((RectTransform)go.transform).anchoredPosition = new Vector2(0f, -i * 26f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
                cr.EnableRectClipping(new Rect(-200f, -300f, 400f, 600f));
                scrollCrs[i] = cr;
            }

            // Canvas 4: ScreenSpaceCamera Canvas (40 renderers on uiCam)
            var camCanvasGo = Track(new GameObject("CamCanvas", typeof(RectTransform)));
            var camCanvas = camCanvasGo.AddComponent<Canvas>();
            camCanvas.renderMode = RenderMode.ScreenSpaceCamera;
            camCanvas.worldCamera = uiCam;
            camCanvas.planeDistance = 20f;
            for (int i = 0; i < 40; i++)
            {
                var go = new GameObject($"CamItem_{i:D2}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(camCanvas.transform, false);
                ((RectTransform)go.transform).anchoredPosition = new Vector2((i % 8) * 30f, (i / 8) * 30f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
            }

            // Canvas 5: WorldSpace Canvas (40 renderers seen by both cameras)
            var worldCanvasGo = Track(new GameObject("WorldCanvas", typeof(RectTransform)));
            worldCanvasGo.transform.position = new Vector3(0f, 0f, 15f);
            var worldCanvas = worldCanvasGo.AddComponent<Canvas>();
            worldCanvas.renderMode = RenderMode.WorldSpace;
            for (int i = 0; i < 40; i++)
            {
                var go = new GameObject($"WorldItem_{i:D2}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(worldCanvas.transform, false);
                ((RectTransform)go.transform).anchoredPosition = new Vector2((i % 8) * 2f, (i / 8) * 2f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
            }

            var mainCtx = MakeCamCtx(mainCam);
            var uiCtx = MakeCamCtx(uiCam);
            var overlayDraws = new List<FrameBuilder.DrawItem>(256);
            var camDraws = new List<FrameBuilder.DrawItem>(128);

            // 1a. Steady-state multi-canvas (Overlay + ScreenSpaceCamera + WorldSpace)
            var s1a = MeasureLoop(_ =>
            {
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
                camDraws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(mainCtx, camDraws);
                CanvasSystem.Instance.CollectCameraDraws(uiCtx, camDraws);
            }, Warmup, Iters);
            Assert.Equal(210, overlayDraws.Count);
            Assert.Equal(120, camDraws.Count);
            Assert.Equal(0L, s1a.TotalBytes);

            // 1b. Multi-canvas partial dirty: 10 dynamic elements change color/pos
            var s1b = MeasureLoop(f =>
            {
                for (int i = 0; i < 10; i++)
                {
                    float a = 0.5f + 0.4f * MathF.Sin(f * 0.1f + i);
                    dynCrs[i].SetColor(new Color(1f, 0.9f, 0.8f, a));
                    dynRts[i].anchoredPosition = new Vector2(i * 40f + MathF.Sin(f * 0.1f) * 5f, 0f);
                }
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
                camDraws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(mainCtx, camDraws);
                CanvasSystem.Instance.CollectCameraDraws(uiCtx, camDraws);
            }, Warmup, Iters);
            Assert.Equal(0L, s1b.TotalBytes);

            // 2a. Frequent SetMesh with no-color meshes (previously allocated Color32[] every SetMesh: 1520 B/f)
            var s2a = MeasureLoop(f =>
            {
                var m = (f & 1) == 0 ? quadNoColorA : quadNoColorB;
                for (int i = 0; i < 10; i++) dynCrs[i].SetMesh(m);
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            }, Warmup, Iters);
            Assert.Equal(0L, s2a.TotalBytes);

            // 2b. Redundant unchanged SetMesh(same) + SetMaterial(same, 0) + CanvasGroup.interactable toggle
            for (int i = 0; i < 10; i++) dynCrs[i].SetMesh(quadColor);
            var s2b = MeasureLoop(f =>
            {
                for (int i = 0; i < 10; i++)
                {
                    dynCrs[i].SetMesh(quadColor);
                    dynCrs[i].SetMaterial(mat, 0);
                }
                staticGroup.interactable = (f & 1) == 0;
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            }, Warmup, Iters);
            Assert.Equal(0L, s2b.TotalBytes);

            // 2c. Continuously moving RectMask2D clip rect across 50 sibling renderers
            // Previously boxed per renderer (5200 B/f); now shares 1 boxed Vector4 (32 B/f).
            var s2c = MeasureLoop(f =>
            {
                var clip = new Rect(-200f + f * 0.5f, -300f, 400f, 600f);
                for (int i = 0; i < 50; i++) scrollCrs[i].EnableRectClipping(clip);
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            }, Warmup, Iters);
            Assert.True(s2c.BytesPerFrame <= 64.0, $"Expected <= 64 B/f for shared clip rect boxing, got {s2c.BytesPerFrame:F1} B/f");

            // 2d. 1000-element single-canvas partial dirty (10 color updates per frame)
            var bigGo = Track(new GameObject("BigCanvas", typeof(RectTransform)));
            var bigCanvas = bigGo.AddComponent<Canvas>();
            bigCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            bigCanvas.sortingOrder = 20;
            var bigCrs = new CanvasRenderer[1000];
            for (int i = 0; i < 1000; i++)
            {
                var go = new GameObject($"Big_{i:D4}", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(bigCanvas.transform, false);
                ((RectTransform)go.transform).anchoredPosition = new Vector2((i % 50) * 12f, (i / 50) * 12f);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
                bigCrs[i] = cr;
            }
            var bigDraws = new List<FrameBuilder.DrawItem>(1300);
            var s2d = MeasureLoop(f =>
            {
                for (int i = 0; i < 10; i++)
                {
                    var cr = bigCrs[(f * 10 + i) % 1000];
                    cr.SetColor((f & 1) == 0 ? new Color(1f, 0.9f, 0.9f, 1f) : Color.white);
                }
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                bigDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(bigDraws);
            }, Warmup, Iters);
            Assert.Equal(0L, s2d.TotalBytes);

            // 2e. Allocation footprint of creating + first collecting 500 unclipped CanvasRenderers
            var memRoot = Track(new GameObject("MemRoot", typeof(RectTransform)));
            var memCanvas = memRoot.AddComponent<Canvas>();
            memCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            memCanvas.sortingOrder = 30;
            var memDraws = new List<FrameBuilder.DrawItem>(2048);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();
            long memBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 500; i++)
            {
                var go = new GameObject("M", typeof(RectTransform), typeof(CanvasRenderer));
                go.transform.SetParent(memCanvas.transform, false);
                var cr = go.GetComponent<CanvasRenderer>();
                cr.SetMesh(quadColor);
                cr.SetMaterial(mat, tex);
            }
            CanvasSystem.Instance.CollectOverlayDraws(memDraws);
            long memAlloc = GC.GetAllocatedBytesForCurrentThread() - memBefore;

            m_Output.WriteLine($"[1a Steady MultiCanvas (210 ov + 80 cam)] {s1a.MsPerFrame:F4} ms/f | {s1a.BytesPerFrame:F1} B/f (total {s1a.TotalBytes} B)");
            m_Output.WriteLine($"[1b PartialDirty MultiCanvas (10/290)  ] {s1b.MsPerFrame:F4} ms/f | {s1b.BytesPerFrame:F1} B/f (total {s1b.TotalBytes} B)");
            m_Output.WriteLine($"[2a SetMesh NoColor (10 meshes/f)      ] {s2a.MsPerFrame:F4} ms/f | {s2a.BytesPerFrame:F1} B/f (total {s2a.TotalBytes} B)");
            m_Output.WriteLine($"[2b Unchanged SetMesh+Mat+Interactable ] {s2b.MsPerFrame:F4} ms/f | {s2b.BytesPerFrame:F1} B/f (total {s2b.TotalBytes} B)");
            m_Output.WriteLine($"[2c Moving ClipRect (50 renderers/f)   ] {s2c.MsPerFrame:F4} ms/f | {s2c.BytesPerFrame:F1} B/f (total {s2c.TotalBytes} B)");
            m_Output.WriteLine($"[2d 1000-elem SingleCanvas PartialDirty] {s2d.MsPerFrame:F4} ms/f | {s2d.BytesPerFrame:F1} B/f (total {s2d.TotalBytes} B)");
            m_Output.WriteLine($"[2e 500-elem Create+FirstDraw Heap     ] {memAlloc / 1024.0:F1} KB ({memAlloc / 500.0:F0} B/elem)");
        }

        [Fact]
        public void SharedUnclippedProperties_ZeroPerRendererDictAndClippingTransitionsCleanly()
        {
            var mat = CreateUiMaterial("ClipShared");
            var quad = CreateQuadMesh(1, 32f, 32f);
            var texRgba = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var texAlpha8 = Track(new Texture2D(4, 4, TextureFormat.Alpha8, false));
            var alphaTex = Track(new Texture2D(4, 4, TextureFormat.Alpha8, false));

            var root = Track(new GameObject("ClipCanvas", typeof(RectTransform)));
            var canvas = root.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;

            var goA = new GameObject("A", typeof(RectTransform), typeof(CanvasRenderer));
            goA.transform.SetParent(root.transform, false);
            var crA = goA.GetComponent<CanvasRenderer>();
            crA.SetMesh(quad);
            crA.SetMaterial(mat, texRgba);

            var goB = new GameObject("B", typeof(RectTransform), typeof(CanvasRenderer));
            goB.transform.SetParent(root.transform, false);
            var crB = goB.GetComponent<CanvasRenderer>();
            crB.SetMesh(quad);
            crB.SetMaterial(mat, texRgba);

            var goC = new GameObject("C_Alpha8", typeof(RectTransform), typeof(CanvasRenderer));
            goC.transform.SetParent(root.transform, false);
            var crC = goC.GetComponent<CanvasRenderer>();
            crC.SetMesh(quad);
            crC.SetMaterial(mat, texAlpha8);

            var draws = new List<FrameBuilder.DrawItem>();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            // Unclipped RGBA renderers share the exact same immutable dictionary instance.
            Assert.Same(draws[0].Properties, draws[1].Properties);
            Assert.Equal(0, (int)draws[0].Properties[s_GammaId]);
            Assert.False(draws[0].Properties.ContainsKey(s_SampleAddId));
            // Unclipped Alpha8 renderer uses the Alpha8 immutable dictionary.
            Assert.NotSame(draws[0].Properties, draws[2].Properties);
            Assert.Equal(new Vector4(1f, 1f, 1f, 0f), (Vector4)draws[2].Properties[s_SampleAddId]);

            // Sibling renderers with identical clip rect share one boxed Vector4.
            var clipRect = new Rect(10f, 20f, 100f, 50f);
            crA.EnableRectClipping(clipRect);
            crA.clippingSoftness = new Vector2(4f, 6f);
            crB.EnableRectClipping(clipRect);
            crB.SetAlphaTexture(alphaTex);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.NotSame(draws[0].Properties, draws[1].Properties);
            Assert.Same(draws[0].Properties[s_ClipRectId], draws[1].Properties[s_ClipRectId]);
            Assert.Equal(new Vector4(10f, 20f, 110f, 70f), (Vector4)draws[0].Properties[s_ClipRectId]);
            Assert.Equal(4f, (float)draws[0].Properties[s_SoftnessXId]);
            Assert.Same(alphaTex, draws[1].Properties[s_AlphaTexId]);

            // Disabling clipping and clearing alpha texture returns both cleanly to shared immutable dict,
            // and clears the stale _AlphaTex reference from crB.m_CanvasProperties so it is not retained.
            crA.DisableRectClipping();
            crB.DisableRectClipping();
            crB.SetAlphaTexture(null);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Same(draws[0].Properties, draws[1].Properties);
            Assert.False(draws[1].Properties.ContainsKey(s_AlphaTexId));
            Assert.False(crB.m_Slot0HasAlphaTex);
            Assert.False(crB.m_CanvasProperties != null && crB.m_CanvasProperties.ContainsKey(s_AlphaTexId));
            Assert.Equal(float.NegativeInfinity, ((Vector4)draws[0].Properties[s_ClipRectId]).x);
            Assert.Equal(0f, (float)draws[0].Properties[s_SoftnessXId]);
        }

        [Fact]
        public void SetMesh_UnchangedSkipsCopy_AndInvalidatesOnContentBoundsAndSelfAlias()
        {
            var mat = CreateUiMaterial("SetMeshCheck");
            var srcMesh = CreateQuadMesh(1, 20f, 10f);
            var go = Track(new GameObject("MeshGo", typeof(RectTransform), typeof(CanvasRenderer)));
            var cr = go.GetComponent<CanvasRenderer>();
            cr.SetMaterial(mat, 0);

            cr.SetMesh(srcMesh);
            int ver1 = cr.m_MeshVersion;
            int vis1 = cr.m_VisualVersion;

            // Unchanged source mesh skips copy and version bump.
            cr.SetMesh(srcMesh);
            Assert.Equal(ver1, cr.m_MeshVersion);
            Assert.Equal(vis1, cr.m_VisualVersion);

            // Control 1: mutating source vertices invalidates SetMesh.
            var verts = srcMesh.vertices;
            verts[1] = new Vector3(99f, 0f, 0f);
            srcMesh.vertices = verts;
            cr.SetMesh(srcMesh);
            Assert.Equal(ver1 + 1, cr.m_MeshVersion);
            Assert.Equal(99f, cr.GetMesh().vertices[1].x);

            // Control 2: mutating only source bounds invalidates SetMesh.
            int ver2 = cr.m_MeshVersion;
            srcMesh.bounds = new Bounds(new Vector3(50f, 50f, 0f), new Vector3(10f, 10f, 2f));
            cr.SetMesh(srcMesh);
            Assert.Equal(ver2 + 1, cr.m_MeshVersion);
            Assert.Equal(new Vector3(50f, 50f, 0f), cr.GetMesh().bounds.center);

            // Control 3: mutating cr.GetMesh() directly causes SetMesh(srcMesh) to restore srcMesh.
            int ver3 = cr.m_MeshVersion;
            var ownVerts = cr.GetMesh().vertices;
            ownVerts[1] = new Vector3(-5f, 0f, 0f);
            cr.GetMesh().vertices = ownVerts;
            cr.SetMesh(srcMesh);
            Assert.Equal(ver3 + 1, cr.m_MeshVersion);
            Assert.Equal(99f, cr.GetMesh().vertices[1].x);

            // Control 4: self-alias SetMesh(GetMesh()) still bumps m_MeshVersion.
            int ver4 = cr.m_MeshVersion;
            cr.SetMesh(cr.GetMesh());
            Assert.Equal(ver4 + 1, cr.m_MeshVersion);

            // Control 5: SetMesh(null) clears once and second call is a no-op.
            int ver5 = cr.m_MeshVersion;
            cr.SetMesh(null);
            Assert.Equal(ver5 + 1, cr.m_MeshVersion);
            Assert.Null(cr.GetMesh());
            cr.SetMesh(null);
            Assert.Equal(ver5 + 1, cr.m_MeshVersion);

            // Control 6: unchanged SetMaterial and repeated Clear() are no-ops.
            int visBeforeMat = cr.m_VisualVersion;
            cr.SetMaterial(mat, 0);
            Assert.Equal(visBeforeMat, cr.m_VisualVersion);
            cr.Clear();
            int visAfterClear = cr.m_VisualVersion;
            cr.Clear();
            Assert.Equal(visAfterClear, cr.m_VisualVersion);
        }

        [Fact]
        public void CanvasGroup_PropagationInteractableAndNestedOverrideSortingParity()
        {
            var mat = CreateUiMaterial("GroupParity");
            var quad = CreateQuadMesh(1, 32f, 32f);

            var rootGo = Track(new GameObject("RootCanvas", typeof(RectTransform)));
            var rootCanvas = rootGo.AddComponent<Canvas>();
            rootCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            var rootGroup = rootGo.AddComponent<CanvasGroup>();
            var recorder = rootGo.AddComponent<GroupChangeRecorder>();

            var childGo = new GameObject("Child", typeof(RectTransform), typeof(CanvasRenderer));
            childGo.transform.SetParent(rootGo.transform, false);
            var childCr = childGo.GetComponent<CanvasRenderer>();
            childCr.SetMesh(quad);
            childCr.SetMaterial(mat, 0);

            var overrideGo = new GameObject("OverrideCanvas", typeof(RectTransform));
            overrideGo.transform.SetParent(rootGo.transform, false);
            var overrideCanvas = overrideGo.AddComponent<Canvas>();
            overrideCanvas.overrideSorting = true;
            overrideCanvas.sortingOrder = 5;
            var overrideGroup = overrideGo.AddComponent<CanvasGroup>();
            var overrideChildGo = new GameObject("OverrideChild", typeof(RectTransform), typeof(CanvasRenderer));
            overrideChildGo.transform.SetParent(overrideGo.transform, false);
            var overrideCr = overrideChildGo.GetComponent<CanvasRenderer>();
            overrideCr.SetMesh(quad);
            overrideCr.SetMaterial(mat, 0);

            var draws = new List<FrameBuilder.DrawItem>();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);
            int rootVisVer = rootCanvas.m_CachedOverlayVisualVer;

            // Toggling interactable and blocksRaycasts sends OnCanvasGroupChanged without visual dirtying.
            int beforeEvents = recorder.Count;
            rootGroup.interactable = false;
            rootGroup.blocksRaycasts = false;
            Assert.Equal(beforeEvents + 2, recorder.Count);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(rootVisVer, rootCanvas.m_CachedOverlayVisualVer);

            // Setting rootGroup.alpha = 0 hides both root child and overrideSorting child.
            rootGroup.alpha = 0f;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Empty(draws);

            // ignoreParentGroups on overrideGroup restores overrideChild while root child stays hidden.
            overrideGroup.ignoreParentGroups = true;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);
            Assert.Equal(5, draws[0].SortingOrder);

            // Disabling rootGroup restores root child too.
            rootGroup.enabled = false;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);

            // WorldSpace canvas under ancestor CanvasGroup alpha 0 -> 1 must not be skipped by CanSkipCameraCanvas.
            var camGo = Track(new GameObject("WsCam"));
            var cam = camGo.AddComponent<Camera>();
            cam.transform.position = new Vector3(0f, 0f, -10f);
            var wsHolder = Track(new GameObject("WsHolder", typeof(RectTransform)));
            var wsGroup = wsHolder.AddComponent<CanvasGroup>();
            wsGroup.alpha = 0f;
            var wsGo = new GameObject("WsCanvas", typeof(RectTransform));
            wsGo.transform.SetParent(wsHolder.transform, false);
            wsGo.transform.position = new Vector3(0f, 0f, 5f);
            var wsCanvas = wsGo.AddComponent<Canvas>();
            wsCanvas.renderMode = RenderMode.WorldSpace;
            var wsItem = new GameObject("WsItem", typeof(RectTransform), typeof(CanvasRenderer));
            wsItem.transform.SetParent(wsGo.transform, false);
            var wsCr = wsItem.GetComponent<CanvasRenderer>();
            wsCr.SetMesh(quad);
            wsCr.SetMaterial(mat, 0);

            var camDraws = new List<FrameBuilder.DrawItem>();
            var ctx = MakeCamCtx(cam);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Empty(camDraws);

            wsGroup.alpha = 1f;
            camDraws.Clear();
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Single(camDraws);
        }

        [Fact]
        public void CompiledEntryCache_PartialDirtyCullTransitionsPopMaterialsAndNestedGammaParity()
        {
            var mat0 = CreateUiMaterial("Compiled0", 3000);
            var mat1 = CreateUiMaterial("Compiled1", 3001);
            var mat2 = CreateUiMaterial("Compiled2", 3002);
            var popMat = CreateUiMaterial("PopMat", 3003);
            var quad = CreateQuadMesh(1, 24f, 24f);

            var rootGo = Track(new GameObject("CompiledCanvas", typeof(RectTransform)));
            var rootCanvas = rootGo.AddComponent<Canvas>();
            rootCanvas.renderMode = RenderMode.ScreenSpaceOverlay;

            var go0 = new GameObject("E0", typeof(RectTransform), typeof(CanvasRenderer));
            go0.transform.SetParent(rootGo.transform, false);
            var cr0 = go0.GetComponent<CanvasRenderer>();
            cr0.SetMesh(quad);
            cr0.SetMaterial(mat0, 0);

            var go1 = new GameObject("E1", typeof(RectTransform), typeof(CanvasRenderer));
            go1.transform.SetParent(go0.transform, false);
            var cr1 = go1.GetComponent<CanvasRenderer>();
            cr1.SetMesh(quad);
            cr1.SetMaterial(mat1, 0);

            // Nested non-overriding canvas with its own vertexColorAlwaysGammaSpace flag.
            var nestedGo = new GameObject("NestedCanvas", typeof(RectTransform));
            nestedGo.transform.SetParent(rootGo.transform, false);
            var nestedCanvas = nestedGo.AddComponent<Canvas>();
            nestedCanvas.overrideSorting = false;
            nestedCanvas.vertexColorAlwaysGammaSpace = false;

            var go2 = new GameObject("E2", typeof(RectTransform), typeof(CanvasRenderer));
            go2.transform.SetParent(nestedGo.transform, false);
            var cr2 = go2.GetComponent<CanvasRenderer>();
            cr2.SetMesh(quad);
            cr2.SetMaterial(mat2, 0);

            var draws = new List<FrameBuilder.DrawItem>();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);
            Assert.Equal(0, (int)draws[2].Properties[s_GammaId]);

            // Cull E0 while E1 and E2 remain cached -> CachedDrawIndex shifts cleanly from [0,1,2] to [-1,0,1].
            cr0.cull = true;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);
            Assert.Equal(3001, draws[0].Queue);
            Assert.Equal(3002, draws[1].Queue);

            // Uncull E0 -> all 3 restored in exact hierarchy order.
            cr0.cull = false;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);

            // Transition popMaterialCount 0 -> 1 -> 0 emits pop draw AFTER child E1, then removes it.
            cr0.popMaterialCount = 1;
            cr0.SetPopMaterial(popMat, 0);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(4, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3003, draws[2].Queue); // pop after child E1
            Assert.Equal(3002, draws[3].Queue);

            cr0.popMaterialCount = 0;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);

            // Toggling nested non-overriding canvas vertexColorAlwaysGammaSpace updates E2 only.
            nestedCanvas.vertexColorAlwaysGammaSpace = true;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(0, (int)draws[0].Properties[s_GammaId]);
            Assert.Equal(0, (int)draws[1].Properties[s_GammaId]);
            Assert.Equal(1, (int)draws[2].Properties[s_GammaId]);

            // Non-RectTransform child under canvas still updates positions cleanly (bypasses whole-canvas cache).
            var plainChild = new GameObject("PlainTransformChild");
            plainChild.transform.SetParent(rootGo.transform, false);
            var plainCr = plainChild.AddComponent<CanvasRenderer>();
            plainCr.SetMesh(quad);
            plainCr.SetMaterial(mat0, 0);
            plainChild.transform.localPosition = new Vector3(10f, 0f, 0f);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(4, draws.Count);
            Assert.False(rootCanvas.m_CachedOverlayValid);

            plainChild.transform.localPosition = new Vector3(75f, 0f, 0f);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(4, draws.Count);
            var prepared = plainCr.PrepareCanvasMesh(Color.white, false, plainChild.transform, rootCanvas.transform, rootCanvas.transform.worldToLocalMatrix, rootCanvas.transform.m_Version, SceneRegistry.HierarchyRevision, false);
            Assert.Equal(75f, prepared.vertices[0].x, 3);
        }

        [Fact]
        public void MultiCameraWorldAndScreenSpaceCanvases_CachingDistanceSortingAndDriveRootRectInvalidation()
        {
            var mat = CreateUiMaterial("MultiCam");
            var quad = CreateQuadMesh(1, 2f, 2f);

            var camAGo = Track(new GameObject("CamA"));
            var camA = camAGo.AddComponent<Camera>();
            camA.transform.position = new Vector3(0f, 0f, -10f);
            camA.nearClipPlane = 0.3f;
            camA.farClipPlane = 200f;

            var camBGo = Track(new GameObject("CamB"));
            var camB = camBGo.AddComponent<Camera>();
            camB.transform.position = new Vector3(0f, 0f, -30f);
            camB.nearClipPlane = 0.3f;
            camB.farClipPlane = 200f;

            var worldGo = Track(new GameObject("SharedWorldCanvas", typeof(RectTransform)));
            worldGo.transform.position = new Vector3(0f, 0f, 10f);
            var worldCanvas = worldGo.AddComponent<Canvas>();
            worldCanvas.renderMode = RenderMode.WorldSpace;
            var worldChild = new GameObject("WItem", typeof(RectTransform), typeof(CanvasRenderer));
            worldChild.transform.SetParent(worldGo.transform, false);
            var worldCr = worldChild.GetComponent<CanvasRenderer>();
            worldCr.SetMesh(quad);
            worldCr.SetMaterial(mat, 0);

            var ssc1Go = Track(new GameObject("Ssc1", typeof(RectTransform)));
            var ssc1 = ssc1Go.AddComponent<Canvas>();
            ssc1.renderMode = RenderMode.ScreenSpaceCamera;
            ssc1.worldCamera = camA;
            ssc1.planeDistance = 20f;
            var ssc1Child = new GameObject("Ssc1Item", typeof(RectTransform), typeof(CanvasRenderer));
            ssc1Child.transform.SetParent(ssc1Go.transform, false);
            var ssc1Cr = ssc1Child.GetComponent<CanvasRenderer>();
            ssc1Cr.SetMesh(quad);
            ssc1Cr.SetMaterial(mat, 0);

            var ssc2Go = Track(new GameObject("Ssc2", typeof(RectTransform)));
            var ssc2 = ssc2Go.AddComponent<Canvas>();
            ssc2.renderMode = RenderMode.ScreenSpaceCamera;
            ssc2.worldCamera = camA;
            ssc2.planeDistance = 10f;

            CanvasSystem.DriveRootRects();
            // Farther planeDistance draws before nearer ScreenSpaceCamera canvas in 6000.0.
            Assert.True(ssc1.renderOrder < ssc2.renderOrder);

            // Moving planeDistance flips renderOrder cleanly.
            ssc1.planeDistance = 5f;
            CanvasSystem.DriveRootRects();
            Assert.True(ssc2.renderOrder < ssc1.renderOrder);

            // Multi-camera collection on shared WorldSpace canvas computes distinct per-camera Distance with 0 B/f steady alloc.
            var ctxA = MakeCamCtx(camA);
            var ctxB = MakeCamCtx(camB);
            var drawsA = new List<FrameBuilder.DrawItem>(8);
            var drawsB = new List<FrameBuilder.DrawItem>(8);
            var steady = MeasureLoop(_ =>
            {
                CanvasSystem.DriveRootRects();
                drawsA.Clear();
                drawsB.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctxA, drawsA);
                CanvasSystem.Instance.CollectCameraDraws(ctxB, drawsB);
            }, warmup: 5, iterations: 50);
            Assert.Equal(0L, steady.TotalBytes);
            Assert.Equal(2, drawsA.Count); // ssc1 + world
            Assert.Single(drawsB);          // world only
            float worldDistA = drawsA[1].Distance;
            float worldDistB = drawsB[0].Distance;
            Assert.True(worldDistB > worldDistA + 15f, $"Expected CamB farther than CamA: A={worldDistA}, B={worldDistB}");

            // Mutating WorldSpace canvas mesh bounds directly invalidates cached Distance.
            worldCr.GetMesh().bounds = new Bounds(new Vector3(0f, 0f, 40f), new Vector3(2f, 2f, 2f));
            drawsB.Clear();
            CanvasSystem.Instance.CollectCameraDraws(ctxB, drawsB);
            Assert.Single(drawsB);
            Assert.True(drawsB[0].Distance > worldDistB + 30f, $"Expected updated distance after bounds change: before={worldDistB}, after={drawsB[0].Distance}");

            // DriveRootRect fast path invalidates on scaleFactor, camera FOV, and direct RectTransform mutation.
            var ssc1Rt = (RectTransform)ssc1Go.transform;
            Vector2 sizeBefore = ssc1Rt.sizeDelta;
            ssc1.scaleFactor = 2f;
            CanvasSystem.DriveRootRects();
            Assert.Equal(sizeBefore.x * 0.5f, ssc1Rt.sizeDelta.x, 2);

            float scaleBeforeFov = ssc1Rt.localScale.x;
            camA.fieldOfView = 90f;
            CanvasSystem.DriveRootRects();
            Assert.True(ssc1Rt.localScale.x > scaleBeforeFov);

            // Direct external mutation of driven RectTransform is snapped back on next DriveRootRects.
            Vector2 drivenSize = ssc1Rt.sizeDelta;
            ssc1Rt.sizeDelta = new Vector2(123f, 456f);
            CanvasSystem.DriveRootRects();
            Assert.Equal(drivenSize, ssc1Rt.sizeDelta);
        }

        [Fact]
        public void DestroyedAndInactiveCleanup_ClearsCacheTailsAndReparentingRebindsOwner()
        {
            var matA = CreateUiMaterial("CleanA", 3000);
            var matB = CreateUiMaterial("CleanB", 3001);
            var quad = CreateQuadMesh(1, 32f, 32f);

            var canvasAGo = Track(new GameObject("CanvasA", typeof(RectTransform)));
            var canvasA = canvasAGo.AddComponent<Canvas>();
            canvasA.renderMode = RenderMode.ScreenSpaceOverlay;
            canvasA.sortingOrder = 1;

            var canvasBGo = Track(new GameObject("CanvasB", typeof(RectTransform)));
            var canvasB = canvasBGo.AddComponent<Canvas>();
            canvasB.renderMode = RenderMode.ScreenSpaceOverlay;
            canvasB.sortingOrder = 2;

            var go1 = new GameObject("Item1", typeof(RectTransform), typeof(CanvasRenderer));
            go1.transform.SetParent(canvasAGo.transform, false);
            var cr1 = go1.GetComponent<CanvasRenderer>();
            cr1.SetMesh(quad);
            cr1.SetMaterial(matA, 0);

            var go2 = new GameObject("Item2", typeof(RectTransform), typeof(CanvasRenderer));
            go2.transform.SetParent(canvasAGo.transform, false);
            var cr2 = go2.GetComponent<CanvasRenderer>();
            cr2.SetMesh(quad);
            cr2.SetMaterial(matB, 0);

            var draws = new List<FrameBuilder.DrawItem>();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);
            Assert.Equal(2, canvasA.m_CachedOverlayCount);
            Assert.Equal(0, cr1.relativeDepth);
            Assert.Equal(1, cr2.relativeDepth);

            // Reparent Item2 from CanvasA to CanvasB -> CanvasA cache tail is cleared, and Item2 rebinds to CanvasB.
            go2.transform.SetParent(canvasBGo.transform, false);
            CanvasSystem.UpdateDepths();
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);
            Assert.Equal(1, canvasA.m_CachedOverlayCount);
            Assert.Null(canvasA.m_CachedOverlayItems[1].Material);
            Assert.Null(canvasA.m_CachedOverlayMeshes[1].Mesh);
            Assert.Equal(1, draws[0].SortingOrder);
            Assert.Equal(2, draws[1].SortingOrder);
            Assert.Equal(0, cr2.relativeDepth);

            // Mutating cr2 color now dirties CanvasB, NOT CanvasA.
            int visA = canvasA.m_LocalVisualVersion;
            int visB = canvasB.m_LocalVisualVersion;
            cr2.SetColor(new Color(0.5f, 0.5f, 0.5f, 1f));
            Assert.Equal(visA, canvasA.m_LocalVisualVersion);
            Assert.Equal(visB + 1, canvasB.m_LocalVisualVersion);

            // Destroying Item2 clears CanvasB's cache cleanly.
            Object.DestroyImmediate(go2);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);
            Assert.Equal(0, canvasB.m_CachedOverlayCount);
            Assert.Null(canvasB.m_CachedOverlayItems[0].Material);

            // Dynamic sortingOrder tie-breaking: equal sortingOrder orders reverse of creation under 6000.0.
            var cEarlyGo = Track(new GameObject("TieEarly", typeof(RectTransform)));
            var cEarly = cEarlyGo.AddComponent<Canvas>();
            cEarly.renderMode = RenderMode.ScreenSpaceOverlay;
            cEarly.sortingOrder = 50;
            var cLateGo = Track(new GameObject("TieLate", typeof(RectTransform)));
            var cLate = cLateGo.AddComponent<Canvas>();
            cLate.renderMode = RenderMode.ScreenSpaceOverlay;
            cLate.sortingOrder = 50;
            Assert.NotEqual(cEarly.renderOrder, cLate.renderOrder);
            cEarly.sortingOrder = 60;
            Assert.True(cLate.renderOrder < cEarly.renderOrder);
        }

        [Fact]
        public void ReviewRegressions_MultiRootReparent_DestroyedCameraSlot_AndTier2MultiMaterialTransitions()
        {
            var mat0 = CreateUiMaterial("Rev0", 3000);
            var mat1 = CreateUiMaterial("Rev1", 3001);
            var mat2 = CreateUiMaterial("Rev2", 3002);
            var tempMat = CreateUiMaterial("RevTemp", 3003);
            var quad = CreateQuadMesh(1, 20f, 20f);

            // 1. Multi-root reparenting: RootA is first in s_Canvases; RootC (ScreenSpaceCamera) is reparented
            // under RootB -> DriveRootRects must release RootC's driven rect AND clear RootC.m_DriveCamera.
            var camGo = Track(new GameObject("RevCam"));
            var cam = camGo.AddComponent<Camera>();
            var tempCamGo = Track(new GameObject("TempCam"));
            var tempCam = tempCamGo.AddComponent<Camera>();

            var rootAGo = Track(new GameObject("RootA", typeof(RectTransform)));
            var rootA = rootAGo.AddComponent<Canvas>();
            rootA.renderMode = RenderMode.ScreenSpaceOverlay;

            var rootBGo = Track(new GameObject("RootB", typeof(RectTransform)));
            var rootB = rootBGo.AddComponent<Canvas>();
            rootB.renderMode = RenderMode.ScreenSpaceOverlay;

            var rootCGo = Track(new GameObject("RootC", typeof(RectTransform)));
            var rootC = rootCGo.AddComponent<Canvas>();
            rootC.renderMode = RenderMode.ScreenSpaceCamera;
            rootC.worldCamera = tempCam;
            rootC.planeDistance = 15f;

            CanvasSystem.DriveRootRects();
            var rootCRt = (RectTransform)rootCGo.transform;
            Assert.Same(rootC, rootCRt.m_DrivenBy);
            Assert.Same(tempCam, rootC.m_DriveCamera);

            // Populate camera cache slot with tempCam, then destroy tempCam and query with cam.
            _ = CanvasSystem.DrawnCameraCanvases(tempCam);
            _ = rootC.renderOrder;
            Object.DestroyImmediate(tempCamGo);
            _ = CanvasSystem.DrawnCameraCanvases(cam);
            // Verify s_CameraCacheSlots no longer retains destroyed tempCam.
            var slotsField = typeof(CanvasSystem).GetField("s_CameraCacheSlots", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
            Assert.NotNull(slotsField);
            var slots = (Array)slotsField.GetValue(null);
            for (int i = 0; i < slots.Length; i++)
            {
                var slotObj = slots.GetValue(i);
                var target = (Camera)slotObj.GetType().GetField("Target", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance).GetValue(slotObj);
                Assert.False(ReferenceEquals(target, tempCam), "Destroyed camera was retained in s_CameraCacheSlots");
            }

            // Reparent RootC under RootB while RootA is first in s_Canvases.
            rootCGo.transform.SetParent(rootBGo.transform, false);
            CanvasSystem.DriveRootRects();
            Assert.Null(rootCRt.m_DrivenBy);
            Assert.Null(rootC.m_DriveCamera);
            Assert.False(rootC.m_DriveCacheValid);

            // 2. Tier 2 multi-material transitions (1 -> 2 -> 1) and destroyed material alongside cached siblings.
            var e0Go = new GameObject("MM0", typeof(RectTransform), typeof(CanvasRenderer));
            e0Go.transform.SetParent(rootAGo.transform, false);
            var cr0 = e0Go.GetComponent<CanvasRenderer>();
            cr0.SetMesh(quad);
            cr0.SetMaterial(mat0, 0);

            var e1Go = new GameObject("MM1", typeof(RectTransform), typeof(CanvasRenderer));
            e1Go.transform.SetParent(rootAGo.transform, false);
            var cr1 = e1Go.GetComponent<CanvasRenderer>();
            cr1.SetMesh(quad);
            cr1.SetMaterial(mat1, 0);

            var e2Go = new GameObject("MM2", typeof(RectTransform), typeof(CanvasRenderer));
            e2Go.transform.SetParent(rootAGo.transform, false);
            var cr2 = e2Go.GetComponent<CanvasRenderer>();
            cr2.SetMesh(quad);
            cr2.SetMaterial(mat2, 0);

            var draws = new List<FrameBuilder.DrawItem>();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);

            // Transition cr0 from 1 material -> 2 materials while cr1 and cr2 stay cached.
            cr0.materialCount = 2;
            cr0.SetMaterial(mat0, 0);
            cr0.SetMaterial(tempMat, 1);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(4, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3003, draws[1].Queue);
            Assert.Equal(3001, draws[2].Queue);
            Assert.Equal(3002, draws[3].Queue);

            // Destroy tempMat while cr0 holds it in slot 1 -> slot 1 is skipped, cr1 and cr2 stay aligned.
            Object.DestroyImmediate(tempMat, true);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);

            // Transition cr0 back to 1 material -> single-draw caching resumes cleanly.
            cr0.materialCount = 1;
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(3000, draws[0].Queue);
            Assert.Equal(3001, draws[1].Queue);
            Assert.Equal(3002, draws[2].Queue);
        }

        sealed class PlaneDistanceMutatingListener : MonoBehaviour
        {
            public Canvas Target;
            public float NextPlaneDistance;
            public bool Triggered;

            void OnRectTransformDimensionsChange()
            {
                if (Triggered || Target == null) return;
                Triggered = true;
                Target.planeDistance = NextPlaneDistance;
            }
        }

        [Fact]
        public void ReviewRegressions_DestroyedMesh_InPlaceMeshMutation_DriveReentrancy_AndCameraCache()
        {
            var mat = CreateUiMaterial("Rev2Mat", 3000);
            var quad = CreateQuadMesh(1, 20f, 20f);
            var draws = new List<FrameBuilder.DrawItem>();

            // 1. P1: Destroyed Mesh on a compiled Tier 2 canvas must emit 0 draws on frame 2,
            //    frame 3 (Tier 1 steady), and frame 4 (Tier 2 partial dirty via sibling).
            var rootGo = Track(new GameObject("DestroyedMeshRoot", typeof(RectTransform)));
            var rootCanvas = rootGo.AddComponent<Canvas>();
            rootCanvas.renderMode = RenderMode.ScreenSpaceOverlay;

            var victimGo = new GameObject("Victim", typeof(RectTransform), typeof(CanvasRenderer));
            victimGo.transform.SetParent(rootGo.transform, false);
            var victimCr = victimGo.GetComponent<CanvasRenderer>();
            victimCr.SetMesh(quad);
            victimCr.SetMaterial(mat, 0);

            var sibGo = new GameObject("Sibling", typeof(RectTransform), typeof(CanvasRenderer));
            sibGo.transform.SetParent(rootGo.transform, false);
            var sibCr = sibGo.GetComponent<CanvasRenderer>();
            sibCr.SetMesh(quad);
            sibCr.SetMaterial(mat, 0);

            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(2, draws.Count);

            // Destroy the CanvasRenderer's retained mesh directly.
            Object.DestroyImmediate(victimCr.GetMesh(), true);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);

            // Frame 3 (Tier 1 steady) must still emit only the sibling draw.
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);

            // Frame 4 (Tier 2 partial dirty on sibling) must still emit only the sibling draw.
            sibCr.SetColor(new Color(0.5f, 0.7f, 0.9f, 1f));
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);

            // 2. P2: Direct in-place mutation of cr.GetMesh() updates IsMeshAllTransparent and PrepareCanvasMesh.
            sibCr.cullTransparentMesh = true;
            var ownedMesh = sibCr.GetMesh();
            ownedMesh.colors32 = new[]
            {
                new Color32(255, 255, 255, 0),
                new Color32(255, 255, 255, 0),
                new Color32(255, 255, 255, 0),
                new Color32(255, 255, 255, 0),
            };
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Empty(draws);

            ownedMesh.colors32 = new[]
            {
                new Color32(255, 255, 255, 255),
                new Color32(255, 255, 255, 255),
                new Color32(255, 255, 255, 255),
                new Color32(255, 255, 255, 255),
            };
            ownedMesh.vertices = new[]
            {
                new Vector3(0f, 0f, 0f),
                new Vector3(100f, 0f, 0f),
                new Vector3(100f, 50f, 0f),
                new Vector3(0f, 50f, 0f),
            };
            ownedMesh.RecalculateBounds();
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Single(draws);
            var preparedField = typeof(CanvasRenderer).GetField("m_PreparedMesh", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            Assert.NotNull(preparedField);
            var preparedMesh = (Mesh)preparedField.GetValue(sibCr);
            Assert.NotNull(preparedMesh);
            Assert.InRange(preparedMesh.bounds.size.x, 99.5f, 100.5f);

            // 3. P2: DriveRootRect re-entrancy when OnRectTransformDimensionsChange mutates planeDistance.
            var driveCamGo = Track(new GameObject("DriveReentryCam"));
            driveCamGo.transform.position = Vector3.zero;
            driveCamGo.transform.rotation = Quaternion.identity;
            var driveCam = driveCamGo.AddComponent<Camera>();

            var sscGo = Track(new GameObject("SscReentry", typeof(RectTransform)));
            var ssc = sscGo.AddComponent<Canvas>();
            ssc.renderMode = RenderMode.ScreenSpaceCamera;
            ssc.worldCamera = driveCam;
            ssc.planeDistance = 20f;
            var listener = sscGo.AddComponent<PlaneDistanceMutatingListener>();
            listener.Target = ssc;
            listener.NextPlaneDistance = 55f;

            // Change scaleFactor to force a dimensions change and fire the listener.
            ssc.scaleFactor = 1.5f;
            CanvasSystem.DriveRootRects();
            Assert.True(listener.Triggered);
            Assert.Equal(55f, ssc.planeDistance);
            // Next DriveRootRects must NOT hit a poisoned cache; it must move the canvas to z=55.
            CanvasSystem.DriveRootRects();
            Assert.InRange(sscGo.transform.position.z, 54.9f, 55.1f);

            // 4. P2: Tier 2 vs Tier 3 bounds parity for single destroyed material on a WorldSpace canvas.
            var wsGo = Track(new GameObject("WsDestroyedMat", typeof(RectTransform)));
            var wsCanvas = wsGo.AddComponent<Canvas>();
            wsCanvas.renderMode = RenderMode.WorldSpace;
            wsGo.transform.position = new Vector3(0f, 0f, 10f);

            var liveGo = new GameObject("WsLive", typeof(RectTransform), typeof(CanvasRenderer));
            liveGo.transform.SetParent(wsGo.transform, false);
            var liveCr = liveGo.GetComponent<CanvasRenderer>();
            liveCr.SetMesh(quad);
            liveCr.SetMaterial(mat, 0);

            var deadMat = CreateUiMaterial("WsDeadMat", 3001);
            var deadMatGo = new GameObject("WsDead", typeof(RectTransform), typeof(CanvasRenderer));
            deadMatGo.transform.SetParent(wsGo.transform, false);
            deadMatGo.transform.localPosition = new Vector3(500f, 0f, 0f);
            var deadMatCr = deadMatGo.GetComponent<CanvasRenderer>();
            deadMatCr.SetMesh(quad);
            deadMatCr.SetMaterial(deadMat, 0);
            Object.DestroyImmediate(deadMat, true);

            var camDraws = new List<FrameBuilder.DrawItem>();
            var ctx = MakeCamCtx(driveCam);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Single(camDraws);
            var tier3Bounds = wsCanvas.m_CachedCullBounds;
            var tier3Distance = camDraws[0].Distance;

            // Trigger Tier 2 partial dirty on liveCr and confirm identical bounds and distance.
            liveCr.SetColor(new Color(0.8f, 0.8f, 0.8f, 1f));
            camDraws.Clear();
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Single(camDraws);
            Assert.Equal(tier3Bounds.center, wsCanvas.m_CachedCullBounds.center);
            Assert.Equal(tier3Bounds.size, wsCanvas.m_CachedCullBounds.size);
            Assert.Equal(tier3Distance, camDraws[0].Distance);

            // 5. P2: DrawnCameraCanvases cache survives unrelated Overlay HUD RectTransform motion.
            var firstCamList = CanvasSystem.DrawnCameraCanvases(driveCam);
            var hudRt = (RectTransform)sibGo.transform;
            var camCacheMeasure = MeasureLoop(f =>
            {
                hudRt.anchoredPosition = new Vector2(123f + f, 45f);
                var nextCamList = CanvasSystem.DrawnCameraCanvases(driveCam);
                Assert.Same(firstCamList, nextCamList);
            }, warmup: 2, iterations: 10);
            Assert.Equal(0L, camCacheMeasure.TotalBytes);

            // 6. P2: Clear() and Canvas.OnEngineDisable() drop retained cache references.
            var alphaTex = Track(new Texture2D(2, 2));
            sibCr.SetAlphaTexture(alphaTex);
            sibCr.EnableRectClipping(new Rect(0, 0, 10, 10));
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            sibCr.Clear();
            Assert.Null(sibCr.m_OwningCanvas);
            Assert.False(sibCr.m_Slot0HasAlphaTex);
            if (sibCr.m_CanvasProperties != null)
                Assert.False(sibCr.m_CanvasProperties.ContainsKey(s_AlphaTexId));

            var nestedGo = new GameObject("NestedRef", typeof(RectTransform));
            nestedGo.transform.SetParent(rootGo.transform, false);
            var nestedCanvas = nestedGo.AddComponent<Canvas>();
            Assert.Same(rootCanvas, nestedCanvas.rootCanvas);
            nestedCanvas.enabled = false;
            var cachedParentField = typeof(Canvas).GetField("m_CachedParentCanvas", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            var cachedRootField = typeof(Canvas).GetField("m_CachedRootCanvas", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            Assert.NotNull(cachedParentField);
            Assert.NotNull(cachedRootField);
            Assert.Null(cachedParentField.GetValue(nestedCanvas));
            Assert.Null(cachedRootField.GetValue(nestedCanvas));
        }
    }
}
