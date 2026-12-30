using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class UguiPanelActivationPerfTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;
        readonly int m_SavedMainThreadId;
        readonly (int Width, int Height) m_SavedScreen;

        interface IBenchLayoutElement
        {
            float PreferredHeight { get; }
        }

        interface IBenchMeshModifier
        {
            void Modify(List<UIVertex> verts);
        }

        sealed class BenchSlotElement : MonoBehaviour, IBenchLayoutElement
        {
            public float PreferredHeight => 250f;
            public int DimensionsChangedCount;
            public int EnableCount;
            public int DisableCount;
            public RectTransform Rect;
            public CanvasRenderer Renderer;
            public Canvas CachedCanvas;

            void OnEnable()
            {
                EnableCount++;
                var canvases = ListPoolScratch<Canvas>.List;
                GetComponentsInParent(false, canvases);
                CachedCanvas = canvases.Count > 0 ? canvases[0] : null;
                canvases.Clear();
            }

            void OnDisable()
            {
                DisableCount++;
                if (Renderer != null) Renderer.Clear();
            }

            void OnRectTransformDimensionsChange() => DimensionsChangedCount++;
        }

        sealed class BenchOutlineModifier : MonoBehaviour, IBenchMeshModifier
        {
            public void Modify(List<UIVertex> verts)
            {
                // Replicates uGUI Outline's 5x vertex expansion (4 shadow offsets + original).
                int origCount = verts.Count;
                if (origCount == 0) return;
                if (verts.Capacity < origCount * 5) verts.Capacity = origCount * 5;
                ApplyOffset(verts, 0, origCount, 1f, 1f);
                ApplyOffset(verts, origCount, origCount * 2, 1f, -1f);
                ApplyOffset(verts, origCount * 2, origCount * 3, -1f, 1f);
                ApplyOffset(verts, origCount * 3, origCount * 4, -1f, -1f);
            }

            static void ApplyOffset(List<UIVertex> verts, int start, int end, float dx, float dy)
            {
                for (int i = start; i < end; i++)
                {
                    var v = verts[i];
                    verts.Add(v);
                    v.position.x += dx;
                    v.position.y += dy;
                    v.color = new Color32(0, 0, 0, 128);
                    verts[i] = v;
                }
            }
        }

        static class ListPoolScratch<T>
        {
            internal static readonly List<T> List = new List<T>(16);
        }

        public UguiPanelActivationPerfTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedVersion = ProjectInfo.UnityVersion;
            m_SavedMainThreadId = PlayerLoopDriver.s_MainThreadId;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            PlayerLoopDriver.s_MainThreadId = Environment.CurrentManagedThreadId;
            m_SavedScreen = Screen.PushTemporarySize(1080, 1920);
            CanvasSystem.ForgetCanvasMaterialsForTests();
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i], true);
            m_Owned.Clear();
            Mesh.ClearDomainState();
            CanvasSystem.ForgetCanvasMaterialsForTests();
            Screen.PopTemporarySize(m_SavedScreen);
            ProjectInfo.UnityVersion = m_SavedVersion;
            PlayerLoopDriver.s_MainThreadId = m_SavedMainThreadId;
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        Material CreateUiMaterial(string name = "UI/Default")
        {
            var shader = Shader.Find(name) ?? Shader.Create(name, 3000);
            Shader.Register(shader);
            return Track(new Material(shader) { name = "BenchUiMat" });
        }

        Font CreateBenchFont(Material mat)
        {
            var font = Track(new Font("BenchFont") { material = mat });
            var infos = new CharacterInfo[95];
            for (int c = 32; c < 127; c++)
            {
                infos[c - 32] = new CharacterInfo
                {
                    index = c,
                    advance = 14,
                    minX = 0,
                    maxX = 12,
                    minY = -3,
                    maxY = 16,
                    uvBottomLeft = new Vector2(0f, 0f),
                    uvBottomRight = new Vector2(0.1f, 0f),
                    uvTopRight = new Vector2(0.1f, 0.1f),
                    uvTopLeft = new Vector2(0f, 0.1f),
                };
            }
            font.characterInfo = infos;
            return font;
        }

        static void PopulateQuadMesh(
            Mesh workerMesh,
            Rect rect,
            Color32 color,
            List<Vector3> pos,
            List<Color32> col,
            List<Vector4> uv0,
            List<Vector4> uv1,
            List<Vector4> uv2,
            List<Vector4> uv3,
            List<Vector3> nrm,
            List<Vector4> tan,
            List<int> idx)
        {
            pos.Clear(); col.Clear(); uv0.Clear(); uv1.Clear(); uv2.Clear(); uv3.Clear(); nrm.Clear(); tan.Clear(); idx.Clear();
            pos.Add(new Vector3(rect.xMin, rect.yMin, 0f));
            pos.Add(new Vector3(rect.xMin, rect.yMax, 0f));
            pos.Add(new Vector3(rect.xMax, rect.yMax, 0f));
            pos.Add(new Vector3(rect.xMax, rect.yMin, 0f));
            for (int i = 0; i < 4; i++)
            {
                col.Add(color);
                uv0.Add(new Vector4(i >= 2 ? 1f : 0f, i == 1 || i == 2 ? 1f : 0f, 0f, 0f));
                uv1.Add(Vector4.zero);
                uv2.Add(Vector4.zero);
                uv3.Add(Vector4.zero);
                nrm.Add(Vector3.back);
                tan.Add(new Vector4(1f, 0f, 0f, -1f));
            }
            idx.Add(0); idx.Add(1); idx.Add(2);
            idx.Add(2); idx.Add(3); idx.Add(0);

            workerMesh.Clear();
            workerMesh.SetVertices(pos);
            workerMesh.SetColors(col);
            workerMesh.SetUVs(0, uv0);
            workerMesh.SetUVs(1, uv1);
            workerMesh.SetUVs(2, uv2);
            workerMesh.SetUVs(3, uv3);
            workerMesh.SetNormals(nrm);
            workerMesh.SetTangents(tan);
            workerMesh.SetTriangles(idx, 0);
            workerMesh.RecalculateBounds();
        }

        static void PopulateOutlinedTextMesh(
            Mesh workerMesh,
            TextGenerator generator,
            string text,
            TextGenerationSettings settings,
            BenchOutlineModifier outline,
            List<UIVertex> stream,
            List<Vector3> pos,
            List<Color32> col,
            List<Vector4> uv0,
            List<Vector4> uv1,
            List<Vector4> uv2,
            List<Vector4> uv3,
            List<Vector3> nrm,
            List<Vector4> tan,
            List<int> idx)
        {
            generator.Populate(text, settings);
            var genVerts = generator.verts;
            int quadCount = genVerts.Count / 4;
            pos.Clear(); col.Clear(); uv0.Clear(); uv1.Clear(); uv2.Clear(); uv3.Clear(); nrm.Clear(); tan.Clear(); idx.Clear();
            for (int q = 0; q < quadCount; q++)
            {
                int b = q * 4;
                for (int k = 0; k < 4; k++)
                {
                    var v = genVerts[b + k];
                    pos.Add(v.position);
                    col.Add(v.color);
                    uv0.Add(v.uv0);
                    uv1.Add(v.uv1);
                    uv2.Add(v.uv2);
                    uv3.Add(v.uv3);
                    nrm.Add(v.normal);
                    tan.Add(v.tangent);
                }
                idx.Add(b); idx.Add(b + 1); idx.Add(b + 2);
                idx.Add(b + 2); idx.Add(b + 3); idx.Add(b);
            }
            CanvasRenderer.CreateUIVertexStream(stream, pos, col, uv0, uv1, uv2, uv3, nrm, tan, idx);
            outline.Modify(stream);
            CanvasRenderer.SplitUIVertexStreams(stream, pos, col, uv0, uv1, uv2, uv3, nrm, tan, idx);

            workerMesh.Clear();
            workerMesh.SetVertices(pos);
            workerMesh.SetColors(col);
            workerMesh.SetUVs(0, uv0);
            workerMesh.SetUVs(1, uv1);
            workerMesh.SetUVs(2, uv2);
            workerMesh.SetUVs(3, uv3);
            workerMesh.SetNormals(nrm);
            workerMesh.SetTangents(tan);
            workerMesh.SetTriangles(idx, 0);
            workerMesh.RecalculateBounds();
        }

        [Fact]
        public void PanelActivation_72SlotNestedLayoutAndMeshRebuild_IsFastAndLowAlloc()
        {
            var uiMat = CreateUiMaterial();
            var font = CreateBenchFont(uiMat);
            var tex = Track(new Texture2D(64, 64));

            var canvasGo = Track(new GameObject("BenchCanvas", typeof(RectTransform), typeof(Canvas)));
            var canvas = canvasGo.GetComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            var canvasRt = (RectTransform)canvasGo.transform;
            canvasRt.sizeDelta = new Vector2(1080f, 1920f);

            var panelGo = Track(new GameObject("Panel", typeof(RectTransform), typeof(CanvasRenderer)));
            var panelRt = (RectTransform)panelGo.transform;
            panelRt.SetParent(canvasRt, false);
            panelRt.anchorMin = Vector2.zero;
            panelRt.anchorMax = Vector2.one;
            panelRt.sizeDelta = Vector2.zero;

            var scrollGo = Track(new GameObject("ScrollView", typeof(RectTransform), typeof(CanvasRenderer)));
            var scrollRt = (RectTransform)scrollGo.transform;
            scrollRt.SetParent(panelRt, false);
            scrollRt.anchorMin = Vector2.zero;
            scrollRt.anchorMax = Vector2.one;
            scrollRt.sizeDelta = new Vector2(-40f, -80f);

            var viewportGo = Track(new GameObject("Viewport", typeof(RectTransform), typeof(CanvasRenderer)));
            var viewportRt = (RectTransform)viewportGo.transform;
            viewportRt.SetParent(scrollRt, false);
            viewportRt.anchorMin = Vector2.zero;
            viewportRt.anchorMax = Vector2.one;
            viewportRt.sizeDelta = Vector2.zero;

            var contentGo = Track(new GameObject("Content", typeof(RectTransform)));
            var contentRt = (RectTransform)contentGo.transform;
            contentRt.SetParent(viewportRt, false);
            contentRt.anchorMin = new Vector2(0f, 1f);
            contentRt.anchorMax = new Vector2(1f, 1f);
            contentRt.pivot = new Vector2(0.5f, 1f);

            const int rows = 24;
            const int cols = 3;
            var rowRects = new List<RectTransform>(rows);
            var slotRects = new List<RectTransform>(rows * cols);
            var quadRenderers = new List<(RectTransform Rt, CanvasRenderer Cr, BenchSlotElement El)>(rows * cols * 3 + 3);
            var textRenderers = new List<(RectTransform Rt, CanvasRenderer Cr, BenchOutlineModifier Out, TextGenerator Gen, string Label)>(rows * cols);

            quadRenderers.Add((panelRt, panelGo.GetComponent<CanvasRenderer>(), null));
            quadRenderers.Add((scrollRt, scrollGo.GetComponent<CanvasRenderer>(), null));
            quadRenderers.Add((viewportRt, viewportGo.GetComponent<CanvasRenderer>(), null));

            for (int r = 0; r < rows; r++)
            {
                var rowGo = Track(new GameObject($"Row_{r}", typeof(RectTransform), typeof(BenchSlotElement)));
                var rowRt = (RectTransform)rowGo.transform;
                rowRt.SetParent(contentRt, false);
                rowRt.anchorMin = new Vector2(0f, 1f);
                rowRt.anchorMax = new Vector2(1f, 1f);
                rowRt.pivot = new Vector2(0.5f, 1f);
                rowRects.Add(rowRt);

                for (int c = 0; c < cols; c++)
                {
                    var slotGo = Track(new GameObject($"Slot_{r}_{c}", typeof(RectTransform), typeof(CanvasRenderer), typeof(BenchSlotElement)));
                    var slotRt = (RectTransform)slotGo.transform;
                    slotRt.SetParent(rowRt, false);
                    var slotEl = slotGo.GetComponent<BenchSlotElement>();
                    slotEl.Rect = slotRt;
                    slotEl.Renderer = slotGo.GetComponent<CanvasRenderer>();
                    slotRects.Add(slotRt);
                    quadRenderers.Add((slotRt, slotEl.Renderer, slotEl));

                    var iconGo = Track(new GameObject("Icon", typeof(RectTransform), typeof(CanvasRenderer), typeof(BenchSlotElement)));
                    var iconRt = (RectTransform)iconGo.transform;
                    iconRt.SetParent(slotRt, false);
                    iconRt.anchorMin = Vector2.zero;
                    iconRt.anchorMax = Vector2.one;
                    iconRt.sizeDelta = new Vector2(-16f, -16f);
                    var iconEl = iconGo.GetComponent<BenchSlotElement>();
                    iconEl.Rect = iconRt;
                    iconEl.Renderer = iconGo.GetComponent<CanvasRenderer>();
                    quadRenderers.Add((iconRt, iconEl.Renderer, iconEl));

                    var lineGo = Track(new GameObject("Line", typeof(RectTransform), typeof(CanvasRenderer), typeof(BenchSlotElement)));
                    var lineRt = (RectTransform)lineGo.transform;
                    lineRt.SetParent(slotRt, false);
                    lineRt.sizeDelta = new Vector2(200f, 4f);
                    var lineEl = lineGo.GetComponent<BenchSlotElement>();
                    lineEl.Rect = lineRt;
                    lineEl.Renderer = lineGo.GetComponent<CanvasRenderer>();
                    quadRenderers.Add((lineRt, lineEl.Renderer, lineEl));

                    var nameGo = Track(new GameObject("Name", typeof(RectTransform), typeof(CanvasRenderer), typeof(BenchSlotElement), typeof(BenchOutlineModifier)));
                    var nameRt = (RectTransform)nameGo.transform;
                    nameRt.SetParent(slotRt, false);
                    nameRt.sizeDelta = new Vector2(240f, 40f);
                    var nameEl = nameGo.GetComponent<BenchSlotElement>();
                    nameEl.Rect = nameRt;
                    nameEl.Renderer = nameGo.GetComponent<CanvasRenderer>();
                    textRenderers.Add((nameRt, nameEl.Renderer, nameGo.GetComponent<BenchOutlineModifier>(), new TextGenerator(), $"Item #{r * cols + c + 1}"));
                }
            }

            var workerMesh = Track(new Mesh { name = "SharedUIWorkerMesh" });
            var pos = new List<Vector3>(256);
            var col = new List<Color32>(256);
            var uv0 = new List<Vector4>(256);
            var uv1 = new List<Vector4>(256);
            var uv2 = new List<Vector4>(256);
            var uv3 = new List<Vector4>(256);
            var nrm = new List<Vector3>(256);
            var tan = new List<Vector4>(256);
            var idx = new List<int>(384);
            var stream = new List<UIVertex>(256);
            var compScratch = new List<Component>(8);
            var canvasSystem = new CanvasSystem();
            var draws = new List<FrameBuilder.DrawItem>(512);

            var textSettings = new TextGenerationSettings
            {
                font = font,
                color = Color.white,
                fontSize = 0,
                scaleFactor = 1f,
                lineSpacing = 1f,
                fontStyle = FontStyle.Normal,
                richText = true,
                textAnchor = TextAnchor.MiddleCenter,
                horizontalOverflow = HorizontalWrapMode.Overflow,
                verticalOverflow = VerticalWrapMode.Overflow,
                generationExtents = new Vector2(240f, 40f),
                pivot = new Vector2(0.5f, 0.5f),
            };

            void RunPanelOpenFrame()
            {
                panelGo.SetActive(true);
                CanvasSystem.DriveRootRects();

                // Grid/nested vertical+horizontal layout pass matching ScrollRect + LayoutGroups.
                float totalHeight = 0f;
                float contentWidth = viewportRt.rect.width;
                for (int r = 0; r < rows; r++)
                {
                    var rowRt = rowRects[r];
                    rowRt.GetComponents(typeof(IBenchLayoutElement), compScratch);
                    float rowH = compScratch.Count > 0 ? ((IBenchLayoutElement)compScratch[0]).PreferredHeight : 250f;
                    rowRt.sizeDelta = new Vector2(0f, rowH);
                    rowRt.anchoredPosition = new Vector2(0f, -totalHeight);
                    float cellW = contentWidth / cols;
                    for (int c = 0; c < cols; c++)
                    {
                        var slotRt = slotRects[r * cols + c];
                        slotRt.GetComponents(typeof(IBenchLayoutElement), compScratch);
                        slotRt.anchorMin = new Vector2(0f, 1f);
                        slotRt.anchorMax = new Vector2(0f, 1f);
                        slotRt.pivot = new Vector2(0f, 1f);
                        slotRt.sizeDelta = new Vector2(cellW, rowH);
                        slotRt.anchoredPosition = new Vector2(c * cellW, 0f);
                    }
                    totalHeight += rowH;
                }
                contentRt.sizeDelta = new Vector2(0f, totalHeight);

                // Rebuild all 219 quad meshes and 72 outlined text meshes through the single shared worker mesh.
                for (int i = 0; i < quadRenderers.Count; i++)
                {
                    var (rt, cr, _) = quadRenderers[i];
                    rt.GetComponents(typeof(IBenchMeshModifier), compScratch);
                    PopulateQuadMesh(workerMesh, rt.rect, new Color32(255, 255, 255, 255), pos, col, uv0, uv1, uv2, uv3, nrm, tan, idx);
                    cr.materialCount = 1;
                    cr.SetMaterial(uiMat, 0);
                    cr.SetTexture(tex);
                    cr.SetMesh(workerMesh);
                }
                for (int i = 0; i < textRenderers.Count; i++)
                {
                    var (rt, cr, outline, gen, label) = textRenderers[i];
                    rt.GetComponents(typeof(IBenchMeshModifier), compScratch);
                    PopulateOutlinedTextMesh(workerMesh, gen, label, textSettings, outline, stream, pos, col, uv0, uv1, uv2, uv3, nrm, tan, idx);
                    cr.materialCount = 1;
                    cr.SetMaterial(uiMat, 0);
                    cr.SetTexture(tex);
                    cr.SetMesh(workerMesh);
                }

                draws.Clear();
                canvasSystem.CollectOverlayDraws(draws);
            }

            // Warmup & verify layout correctness on initial open.
            for (int w = 0; w < 4; w++)
            {
                panelGo.SetActive(false);
                RunPanelOpenFrame();
            }

            // Verify exact layout geometry & overlay draws.
            Assert.Equal(rows * 250f, contentRt.rect.height, 3);
            Assert.Equal(1040f, contentRt.rect.width, 3);
            Assert.Equal(1040f / cols, slotRects[0].rect.width, 3);
            Assert.Equal(250f, slotRects[0].rect.height, 3);
            Assert.Equal(quadRenderers.Count + textRenderers.Count, draws.Count);
            Assert.Same(canvas, quadRenderers[3].El.CachedCanvas);

            // Capture own mesh content versions before close/re-open with identical geometry.
            var sampleQuadMesh = quadRenderers[4].Cr.GetMesh();
            var sampleTextMesh = textRenderers[0].Cr.GetMesh();
            int sampleQuadOwnVer = sampleQuadMesh.m_ContentVersion;
            int sampleTextOwnVer = sampleTextMesh.m_ContentVersion;

            // Measure warmed panel re-open (close -> open + layout + 291 mesh rebuilds + collect).
            for (int i = 0; i < 2; i++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
            const int iters = 10;
            var openMs = new double[iters];
            long totalAlloc = 0;
            for (int it = 0; it < iters; it++)
            {
                panelGo.SetActive(false);
                EmptyAllocationContext();
                long a0 = GC.GetAllocatedBytesForCurrentThread();
                long t0 = Stopwatch.GetTimestamp();
                RunPanelOpenFrame();
                long t1 = Stopwatch.GetTimestamp();
                long a1 = GC.GetAllocatedBytesForCurrentThread();
                openMs[it] = (t1 - t0) * 1000.0 / Stopwatch.Frequency;
                totalAlloc += a1 - a0;
            }
            Array.Sort(openMs);
            double medianMs = openMs[iters / 2];
            double avgBytes = (double)totalAlloc / iters;

            m_Output.WriteLine($"72-slot nested panel open: median={medianMs:F3} ms (min={openMs[0]:F3} ms), alloc={avgBytes:F0} B/open, draws={draws.Count}");

            // Identical geometry across close/re-open preserves m_Own.m_ContentVersion (no redundant GPU upload).
            Assert.Same(sampleQuadMesh, quadRenderers[4].Cr.GetMesh());
            Assert.Same(sampleTextMesh, textRenderers[0].Cr.GetMesh());
            Assert.Equal(sampleQuadOwnVer, quadRenderers[4].Cr.GetMesh().m_ContentVersion);
            Assert.Equal(sampleTextOwnVer, textRenderers[0].Cr.GetMesh().m_ContentVersion);

            // Before the fix, shared worker-mesh alternation & UI vertex streaming allocated >1.7 MB per open.
            Assert.True(avgBytes <= 16_384, $"Expected <= 16 KB per warmed 72-slot panel open, got {avgBytes:F0} B.");
            Assert.True(medianMs <= 60.0, $"Expected median warmed 72-slot panel open <= 60 ms, got {medianMs:F3} ms.");
        }

        [Fact]
        public void RectTransformCache_InvalidatesOnSelfParentResizeAndReparent()
        {
            var rootA = Track(new GameObject("RootA", typeof(RectTransform)));
            var rtA = (RectTransform)rootA.transform;
            rtA.sizeDelta = new Vector2(800f, 600f);

            var mid = Track(new GameObject("Mid", typeof(RectTransform)));
            var rtMid = (RectTransform)mid.transform;
            rtMid.SetParent(rtA, false);
            rtMid.anchorMin = Vector2.zero;
            rtMid.anchorMax = Vector2.one;
            rtMid.sizeDelta = new Vector2(-100f, -50f);

            var leaf = Track(new GameObject("Leaf", typeof(RectTransform)));
            var rtLeaf = (RectTransform)leaf.transform;
            rtLeaf.SetParent(rtMid, false);
            rtLeaf.anchorMin = Vector2.zero;
            rtLeaf.anchorMax = Vector2.one;
            rtLeaf.sizeDelta = Vector2.zero;

            Assert.Equal(700f, rtLeaf.rect.width, 3);
            Assert.Equal(550f, rtLeaf.rect.height, 3);

            // Resize ancestor -> multi-level stretch child must reflect updated rect immediately.
            rtA.sizeDelta = new Vector2(1200f, 900f);
            Assert.Equal(1100f, rtMid.rect.width, 3);
            Assert.Equal(1100f, rtLeaf.rect.width, 3);
            Assert.Equal(850f, rtLeaf.rect.height, 3);

            // Self anchor / pivot / sizeDelta mutations invalidate cache.
            rtLeaf.sizeDelta = new Vector2(-20f, -10f);
            Assert.Equal(1080f, rtLeaf.rect.width, 3);
            rtLeaf.pivot = new Vector2(0f, 0f);
            Assert.Equal(0f, rtLeaf.rect.xMin, 3);

            // Reparent to differently sized parent invalidates cache.
            var rootB = Track(new GameObject("RootB", typeof(RectTransform)));
            var rtB = (RectTransform)rootB.transform;
            rtB.sizeDelta = new Vector2(400f, 300f);
            rtLeaf.SetParent(rtB, false);
            Assert.Equal(380f, rtLeaf.rect.width, 3);
            Assert.Equal(290f, rtLeaf.rect.height, 3);
        }

        [Fact]
        public void ComponentQueries_InterfaceQueriesRespectTransformIEnumerableAndCanvasParentWalk()
        {
            var canvasGo = Track(new GameObject("RootCanvas", typeof(RectTransform), typeof(Canvas)));
            var inactiveMid = Track(new GameObject("InactiveMid", typeof(RectTransform), typeof(Canvas)));
            inactiveMid.transform.SetParent(canvasGo.transform, false);
            inactiveMid.SetActive(false);

            var childGo = Track(new GameObject("Child", typeof(RectTransform), typeof(CanvasRenderer), typeof(BenchSlotElement)));
            childGo.transform.SetParent(inactiveMid.transform, false);

            // Transform implements IEnumerable: interface queries for IEnumerable must still return RectTransform.
            var enums = new List<Component>();
            childGo.GetComponents(typeof(IEnumerable), enums);
            Assert.Contains(childGo.transform, enums);

            // Custom interface query skips Transform and CanvasRenderer and finds BenchSlotElement.
            var layoutEls = new List<Component>();
            childGo.GetComponents(typeof(IBenchLayoutElement), layoutEls);
            var singleEl = Assert.Single(layoutEls);
            Assert.IsType<BenchSlotElement>(singleEl);
            Assert.True(childGo.TryGetComponent(typeof(IBenchLayoutElement), out var found));
            Assert.Same(singleEl, found);
            Assert.False(childGo.TryGetComponent(typeof(IBenchMeshModifier), out _));

            // Active-only parent query skips inactiveMid and still finds active RootCanvas above it.
            var activeCanvases = new List<Canvas>();
            childGo.GetComponentsInParent(false, activeCanvases);
            var foundCanvas = Assert.Single(activeCanvases);
            Assert.Same(canvasGo.GetComponent<Canvas>(), foundCanvas);

            var allCanvases = new List<Canvas>();
            childGo.GetComponentsInParent(true, allCanvases);
            Assert.Equal(2, allCanvases.Count);
        }

        [Fact]
        public void CanvasRenderer_SetMeshAfterClear_ReusesIdenticalAndUpdatesOnMutation()
        {
            var go = Track(new GameObject("UiNode", typeof(RectTransform), typeof(CanvasRenderer)));
            var cr = go.GetComponent<CanvasRenderer>();
            var worker = Track(new Mesh { name = "Worker" });

            var verts = new Vector3[] { new Vector3(0, 0, 0), new Vector3(0, 10, 0), new Vector3(10, 10, 0), new Vector3(10, 0, 0) };
            var cols = new Color32[] { new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255), new Color32(255, 255, 255, 255) };
            var tris = new int[] { 0, 1, 2, 2, 3, 0 };

            worker.Clear();
            worker.SetVertices(verts);
            worker.SetColors(cols);
            worker.SetTriangles(tris, 0);
            worker.RecalculateBounds();
            cr.SetMesh(worker);
            var retainedMesh = cr.GetMesh();
            Assert.NotNull(retainedMesh);
            int verAfterFirst = retainedMesh.m_ContentVersion;

            // Clear and re-submit identical geometry: retained mesh content version stays unchanged.
            cr.Clear();
            Assert.Null(cr.GetMesh());
            worker.Clear();
            worker.SetVertices(verts);
            worker.SetColors(cols);
            worker.SetTriangles(tris, 0);
            worker.RecalculateBounds();
            cr.SetMesh(worker);
            Assert.Same(retainedMesh, cr.GetMesh());
            Assert.Equal(verAfterFirst, retainedMesh.m_ContentVersion);

            // Mutate vertex color and re-submit: must detect change and update retained mesh.
            cols[0] = new Color32(10, 20, 30, 255);
            worker.Clear();
            worker.SetVertices(verts);
            worker.SetColors(cols);
            worker.SetTriangles(tris, 0);
            worker.RecalculateBounds();
            cr.SetMesh(worker);
            Assert.NotEqual(verAfterFirst, cr.GetMesh().m_ContentVersion);
            Assert.Equal(new Color32(10, 20, 30, 255), cr.GetMesh().colors32[0]);
        }

        [Fact]
        public void Mesh_RecalculateBounds_HandlesCacheHitAndInvalidationsCorrectly()
        {
            var mesh = Track(new Mesh { name = "BoundsMesh" });
            var verts = new Vector3[] { new Vector3(1, 2, 0), new Vector3(1, 6, 0), new Vector3(5, 6, 0), new Vector3(5, 2, 0) };
            var tris = new int[] { 0, 1, 2, 2, 3, 0 };

            mesh.Clear();
            mesh.SetVertices(verts);
            mesh.SetTriangles(tris, 0);
            mesh.RecalculateBounds();
            Assert.Equal(new Bounds(new Vector3(3, 4, 0), new Vector3(4, 4, 0)), mesh.bounds);
            Assert.Equal(new Bounds(new Vector3(3, 4, 0), new Vector3(4, 4, 0)), mesh.GetSubMesh(0).bounds);

            // Manual bounds overwrite must be recomputed on RecalculateBounds().
            mesh.bounds = new Bounds(Vector3.zero, Vector3.one);
            Assert.Equal(new Bounds(Vector3.zero, Vector3.one), mesh.bounds);
            mesh.RecalculateBounds();
            Assert.Equal(new Bounds(new Vector3(3, 4, 0), new Vector3(4, 4, 0)), mesh.bounds);

            // Same-count vertex update does not auto-update bounds until RecalculateBounds() runs.
            var moved = new Vector3[] { new Vector3(10, 20, 0), new Vector3(10, 30, 0), new Vector3(20, 30, 0), new Vector3(20, 20, 0) };
            mesh.SetVertices(moved);
            Assert.Equal(new Bounds(new Vector3(3, 4, 0), new Vector3(4, 4, 0)), mesh.bounds);
            mesh.RecalculateBounds();
            Assert.Equal(new Bounds(new Vector3(15, 25, 0), new Vector3(10, 10, 0)), mesh.bounds);
            Assert.Equal(new Bounds(new Vector3(15, 25, 0), new Vector3(10, 10, 0)), mesh.GetSubMesh(0).bounds);

            // SetTriangles(..., calculateBounds: false) keeps stale submesh bounds until RecalculateBounds().
            var subTris = new int[] { 0, 1, 2 };
            mesh.SetVertices(verts);
            mesh.SetTriangles(subTris, 0, calculateBounds: false);
            mesh.RecalculateBounds();
            Assert.Equal(new Bounds(new Vector3(3, 4, 0), new Vector3(4, 4, 0)), mesh.GetSubMesh(0).bounds);
        }

        [Fact]
        public void Mesh_OverrideVertexChannels_DoesNotPoolBorrowedArrays()
        {
            var src = Track(new Mesh { name = "Src" });
            var dst = Track(new Mesh { name = "Dst" });
            var other = Track(new Mesh { name = "Other" });

            var srcVerts = new Vector3[] { new Vector3(1, 2, 3), new Vector3(4, 5, 6), new Vector3(7, 8, 9) };
            var srcNorms = new Vector3[] { Vector3.up, Vector3.right, Vector3.forward };
            var srcUvs = new Vector4[] { new Vector4(0.1f, 0.2f, 0, 0), new Vector4(0.3f, 0.4f, 0, 0), new Vector4(0.5f, 0.6f, 0, 0) };
            src.SetVertices(srcVerts);
            src.SetNormals(srcNorms);
            src.SetUVs(0, srcUvs);
            src.SetTriangles(new[] { 0, 1, 2 }, 0);

            dst.SetVertices(new Vector3[3]);
            dst.OverrideVertexChannels(src);

            // Mutating dst directly while borrowed must not overwrite src's arrays.
            dst.SetVertices(new Vector3[] { new Vector3(99, 99, 99), new Vector3(98, 98, 98), new Vector3(97, 97, 97) });
            dst.SetUVs(0, new Vector4[] { Vector4.zero, Vector4.zero, Vector4.zero });
            Assert.Equal(srcVerts, src.vertices);
            Assert.Equal(srcUvs[0], src.m_UVs[0][0]);

            // Re-borrow, Clear(), reuse dst (two-step leak check), Clear() again, then allocate on other.
            dst.OverrideVertexChannels(src);
            dst.Clear();
            dst.SetVertices(new Vector3[] { Vector3.zero, Vector3.zero, Vector3.zero });
            dst.SetNormals(new Vector3[] { Vector3.zero, Vector3.zero, Vector3.zero });
            dst.SetUVs(0, new Vector4[] { Vector4.zero, Vector4.zero, Vector4.zero });
            Assert.Equal(srcVerts, src.vertices);
            Assert.Equal(srcNorms, src.normals);
            Assert.Equal(srcUvs[0], src.m_UVs[0][0]);

            dst.Clear();
            other.Clear();
            other.SetVertices(new Vector3[] { Vector3.one, Vector3.one, Vector3.one });
            other.SetNormals(new Vector3[] { Vector3.one, Vector3.one, Vector3.one });
            Assert.Equal(srcVerts, src.vertices);
            Assert.Equal(srcNorms, src.normals);

            // CopyGeometryCore onto a borrowed mesh must not overwrite src's arrays.
            dst.OverrideVertexChannels(src);
            dst.CopyGeometryForCanvasPrepare(other);
            dst.m_Vertices[0] = new Vector3(-5, -5, -5);
            Assert.Equal(srcVerts, src.vertices);

            // Externally adopted buffers (AdoptVertices / AdoptDeformedGeometry) must not be pooled or mutated on Clear/reuse.
            var callerVerts = new Vector3[] { new Vector3(11, 12, 13), new Vector3(14, 15, 16), new Vector3(17, 18, 19) };
            var callerNorms = new Vector3[] { Vector3.down, Vector3.left, Vector3.back };
            var adopted = Track(new Mesh { name = "Adopted" });
            adopted.AdoptDeformedGeometry(callerVerts, callerNorms, null, new Bounds(Vector3.zero, Vector3.one));
            adopted.Clear();
            adopted.SetVertices(new Vector3[] { Vector3.zero, Vector3.zero, Vector3.zero });
            adopted.SetNormals(new Vector3[] { Vector3.zero, Vector3.zero, Vector3.zero });
            adopted.Clear();
            other.Clear();
            other.SetVertices(new Vector3[] { Vector3.one, Vector3.one, Vector3.one });
            other.SetNormals(new Vector3[] { Vector3.one, Vector3.one, Vector3.one });
            Assert.Equal(new Vector3(11, 12, 13), callerVerts[0]);
            Assert.Equal(Vector3.down, callerNorms[0]);
        }

        [Fact]
        public void RectTransformCache_InvalidatesDescendantsOnSetParentWorldPositionStays()
        {
            var oldRootGo = Track(new GameObject("OldRoot", typeof(RectTransform)));
            var newRootGo = Track(new GameObject("NewRoot", typeof(RectTransform)));
            var parentGo = Track(new GameObject("Parent", typeof(RectTransform)));
            var childGo = Track(new GameObject("Child", typeof(RectTransform)));
            var grandGo = Track(new GameObject("Grandchild", typeof(RectTransform)));

            var oldRoot = (RectTransform)oldRootGo.transform;
            var newRoot = (RectTransform)newRootGo.transform;
            var parent = (RectTransform)parentGo.transform;
            var child = (RectTransform)childGo.transform;
            var grand = (RectTransform)grandGo.transform;

            oldRoot.sizeDelta = new Vector2(100f, 100f);
            newRoot.sizeDelta = new Vector2(500f, 500f);

            parent.SetParent(oldRoot, false);
            parent.anchorMin = Vector2.zero;
            parent.anchorMax = Vector2.one;
            parent.sizeDelta = Vector2.zero;
            // Simulate a newly loaded / unnotified RectTransform (m_HasLastRect == false).
            parent.m_HasLastRect = false;

            child.SetParent(parent, false);
            child.anchorMin = Vector2.zero;
            child.anchorMax = Vector2.one;
            child.sizeDelta = Vector2.zero;

            grand.SetParent(child, false);
            grand.anchorMin = Vector2.zero;
            grand.anchorMax = Vector2.one;
            grand.sizeDelta = Vector2.zero;

            // Populate caches on Parent, Child, and Grandchild.
            Assert.Equal(new Vector2(100f, 100f), grand.rect.size);
            Assert.Equal(new Vector2(100f, 100f), child.rect.size);

            // Reparent with worldPositionStays: true while OldRoot & NewRoot share world pose.
            parent.SetParent(newRoot, worldPositionStays: true);
            Assert.Equal(new Vector2(500f, 500f), parent.rect.size);
            Assert.Equal(new Vector2(500f, 500f), child.rect.size);
            Assert.Equal(new Vector2(500f, 500f), grand.rect.size);
        }

        [Fact]
        public void Mesh_UpdateBounds_NaNIsOrderIndependentAndMatchesSubMesh()
        {
            var meshA = Track(new Mesh { name = "NaNFirst" });
            meshA.SetVertices(new[] { new Vector3(float.NaN, 0f, 0f), new Vector3(1f, 2f, 0f), new Vector3(5f, 6f, 0f) });
            meshA.SetTriangles(new[] { 0, 1, 2 }, 0);
            meshA.RecalculateBounds();

            var meshB = Track(new Mesh { name = "NaNMiddle" });
            meshB.SetVertices(new[] { new Vector3(1f, 2f, 0f), new Vector3(float.NaN, 0f, 0f), new Vector3(5f, 6f, 0f) });
            meshB.SetTriangles(new[] { 0, 1, 2 }, 0);
            meshB.RecalculateBounds();

            Assert.Equal(meshB.bounds, meshA.bounds);
            Assert.Equal(meshA.GetSubMesh(0).bounds, meshA.bounds);
            Assert.Equal(new Bounds(new Vector3(3f, 3f, 0f), new Vector3(4f, 6f, 0f)), meshA.bounds);
        }

        [Fact]
        public void Mesh_HasIdenticalCanvasGeometry_RejectsStreamedAndPendingNativeSkin()
        {
            var a = Track(new Mesh { name = "A" });
            var b = Track(new Mesh { name = "B" });
            var verts = new Vector3[] { Vector3.zero, Vector3.up, Vector3.right };
            var tris = new[] { 0, 1, 2 };
            a.SetVertices(verts);
            a.SetTriangles(tris, 0);
            b.SetVertices(verts);
            b.SetTriangles(tris, 0);
            Assert.True(a.HasIdenticalCanvasGeometry(b));

            a.m_StreamVertexCount = 2;
            Assert.False(a.HasIdenticalCanvasGeometry(b));
            a.m_StreamVertexCount = -1;

            b.m_StreamIndexCount = 3;
            Assert.False(a.HasIdenticalCanvasGeometry(b));
            b.m_StreamIndexCount = -1;

            a.m_NativeSkinReadbackPending = true;
            Assert.False(a.HasIdenticalCanvasGeometry(b));
            a.m_NativeSkinReadbackPending = false;
            Assert.True(a.HasIdenticalCanvasGeometry(b));
        }
    }
}
