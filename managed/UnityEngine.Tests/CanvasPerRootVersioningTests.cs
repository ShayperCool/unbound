using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEditor;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression and parity tests for per-Canvas versioning (RectVersion, HierarchyVersion,
    /// incremental UpdateDepths) proving that mutating one Canvas or non-UI GameObjects never
    /// busts unrelated Canvases' Tier-1/Tier-2 caches, frustum cull bounds, or depth tables,
    /// while preserving exact Unity 6000.0 draw and depth parity across every topology change.
    /// </summary>
    [Collection("Frames")]
    public sealed class CanvasPerRootVersioningTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;

        public CanvasPerRootVersioningTests()
        {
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

        Mesh CreateQuadMesh(float w = 10f, float h = 10f)
        {
            var m = Track(new Mesh
            {
                name = "PerRootQuad",
                vertices = new[]
                {
                    new Vector3(0f, 0f, 0f),
                    new Vector3(w, 0f, 0f),
                    new Vector3(w, h, 0f),
                    new Vector3(0f, h, 0f),
                },
                uv = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(1f, 1f),
                    new Vector2(0f, 1f),
                },
                colors32 = new[]
                {
                    new Color32(255, 255, 255, 255),
                    new Color32(255, 255, 255, 255),
                    new Color32(255, 255, 255, 255),
                    new Color32(255, 255, 255, 255),
                },
            });
            m.SetTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 0);
            m.RecalculateBounds();
            return m;
        }

        Material CreateUiMaterial(string suffix, int queue = 3000)
        {
            var shader = Track(ShaderUtil.CreateShaderAsset(
                $"Shader \"Tests/CanvasPerRoot/{suffix}\" {{ Properties {{ _MainTex (\"Tex\", 2D) = \"white\" {{}} }} SubShader {{ Tags {{ \"Queue\"=\"Transparent\" }} Pass {{ }} }} }}"));
            return Track(new Material(shader) { name = "Mat_" + suffix, renderQueue = queue, m_Handle = 9900UL + (ulong)m_Owned.Count, m_Dirty = false });
        }

        Camera CreateCamera(string name, Vector3 pos)
        {
            var go = Track(new GameObject(name));
            var cam = go.AddComponent<Camera>();
            cam.transform.position = pos;
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 200f;
            return cam;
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

        Canvas CreateCanvas(string name, RenderMode mode, int sortingOrder = 0)
        {
            var go = Track(new GameObject(name, typeof(RectTransform)));
            var c = go.AddComponent<Canvas>();
            c.renderMode = mode;
            c.sortingOrder = sortingOrder;
            return c;
        }

        static (GameObject Go, RectTransform Rect, CanvasRenderer Cr) AddUiElement(
            string name, Transform parent, Mesh mesh, Material mat, Vector2 pos = default)
        {
            var go = new GameObject(name, typeof(RectTransform), typeof(CanvasRenderer));
            go.transform.SetParent(parent, false);
            var rt = (RectTransform)go.transform;
            rt.anchoredPosition = pos;
            var cr = go.GetComponent<CanvasRenderer>();
            cr.SetMesh(mesh);
            cr.SetMaterial(mat, 0);
            cr.SetColor(Color.white);
            return (go, rt, cr);
        }

        static readonly System.Reflection.FieldInfo s_PreparedMeshField =
            typeof(CanvasRenderer).GetField("m_PreparedMesh", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);

        static Mesh PreparedMesh(CanvasRenderer cr) => (Mesh)s_PreparedMeshField.GetValue(cr);

        static void ResetCounters()
        {
            CanvasSystem.s_Tier1Hits = 0;
            CanvasSystem.s_Tier2Hits = 0;
            CanvasSystem.s_Tier3Walks = 0;
            CanvasSystem.s_DepthCanvasWalks = 0;
        }

        [Fact]
        public void RectTransformMutationInOneCanvas_PreservesTier1AndFrustumCullOnAllOtherCanvases()
        {
            var mat = CreateUiMaterial("RectIso");
            var quad = CreateQuadMesh(2f, 2f);
            var cam = CreateCamera("MainCam", new Vector3(0f, 0f, -10f));
            var ctx = MakeCamCtx(cam);

            // Persistent HUD Canvas A (animated) + Sibling Overlay Canvas B (static)
            var hudA = CreateCanvas("HudA", RenderMode.ScreenSpaceOverlay, sortingOrder: 0);
            var (_, animRt, animCr) = AddUiElement("AnimButton", hudA.transform, quad, mat, new Vector2(10f, 0f));
            AddUiElement("StaticHudChild", hudA.transform, quad, mat, new Vector2(50f, 0f));

            var hudB = CreateCanvas("HudB", RenderMode.ScreenSpaceOverlay, sortingOrder: 1);
            AddUiElement("HudBChild", hudB.transform, quad, mat, new Vector2(20f, 0f));

            // 50 pooled WorldSpace Canvases: 40 inside frustum, 10 far outside frustum
            const int TotalWorld = 50;
            const int VisibleWorld = 40;
            for (int i = 0; i < TotalWorld; i++)
            {
                var ws = CreateCanvas($"World_{i:D2}", RenderMode.WorldSpace);
                ws.transform.position = i < VisibleWorld
                    ? new Vector3((i % 8) - 4f, (i / 8) - 2f, 15f)
                    : new Vector3(5000f + i * 10f, 0f, 15f);
                AddUiElement("Bar", ws.transform, quad, mat);
            }

            var overlayDraws = new List<FrameBuilder.DrawItem>(16);
            var camDraws = new List<FrameBuilder.DrawItem>(64);

            // Warmup frame 1: populates caches & cull bounds
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Equal(3, overlayDraws.Count);
            Assert.Equal(VisibleWorld + 10, camDraws.Count); // first pass builds cull bounds for all 50

            // Warmup frame 2: steady state — 10 out-of-frustum world canvases now culled in O(1)
            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Equal(3, overlayDraws.Count);
            Assert.Equal(VisibleWorld, camDraws.Count);
            Assert.Equal(2 + VisibleWorld, CanvasSystem.s_Tier1Hits);
            Assert.Equal(0, CanvasSystem.s_Tier2Hits);
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);

            // Frame 3: mutate RectTransform in HudA (position, size, rotation, scale)
            animRt.anchoredPosition = new Vector2(137f, 24f);
            animRt.sizeDelta = new Vector2(80f, 30f);
            animRt.localScale = new Vector3(1.5f, 1.5f, 1f);

            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            // HudA misses Tier-1 -> hits Tier-2 (0 Tier-3 walks).
            // HudB + all 40 visible WorldSpace Canvases hit Tier-1, and 10 culled stay culled!
            Assert.Equal(3, overlayDraws.Count);
            Assert.Equal(VisibleWorld, camDraws.Count);
            Assert.Equal(1 + VisibleWorld, CanvasSystem.s_Tier1Hits);
            Assert.Equal(1, CanvasSystem.s_Tier2Hits);
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);

            // Verify HudA's prepared mesh actually reflected the moved RectTransform!
            var movedVerts = PreparedMesh(animCr).vertices;
            Assert.True(movedVerts[0].x > 100f, $"Expected updated HudA vertex x > 100, got {movedVerts[0].x}");
        }

        [Fact]
        public void NonUiGameObjectMutations_NeverBustAnyCanvasCacheOrDepths()
        {
            var mat = CreateUiMaterial("NonUiIso");
            var quad = CreateQuadMesh(2f, 2f);
            var cam = CreateCamera("Cam", new Vector3(0f, 0f, -10f));
            var ctx = MakeCamCtx(cam);

            var hud = CreateCanvas("Hud", RenderMode.ScreenSpaceOverlay);
            AddUiElement("HudItem", hud.transform, quad, mat);

            var ws = CreateCanvas("Ws", RenderMode.WorldSpace);
            ws.transform.position = new Vector3(0f, 0f, 15f);
            AddUiElement("WsItem", ws.transform, quad, mat);

            var worldParent = Track(new GameObject("WorldParent"));
            var worldChild = Track(new GameObject("WorldChild"));
            var worldSibling = Track(new GameObject("WorldSibling"));
            worldChild.transform.SetParent(worldParent.transform, false);
            worldSibling.transform.SetParent(worldParent.transform, false);

            var overlayDraws = new List<FrameBuilder.DrawItem>(8);
            var camDraws = new List<FrameBuilder.DrawItem>(8);
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            // Mutate non-UI GameObjects in every way: SetActive, SetParent, SetSiblingIndex, AddComponent, DestroyImmediate.
            int topoBefore = CanvasSystem.s_CanvasTopologyVersion;
            int anyHierBefore = CanvasSystem.s_AnyCanvasHierarchyVersion;
            worldChild.SetActive(false);
            worldChild.SetActive(true);
            worldChild.transform.SetAsLastSibling();
            worldChild.transform.SetParent(null, false);
            worldChild.transform.SetParent(worldParent.transform, false);
            worldChild.AddComponent<BoxCollider>();
            var temp = new GameObject("TempWorld");
            temp.transform.SetParent(worldParent.transform, false);
            Object.DestroyImmediate(temp);

            Assert.Equal(topoBefore, CanvasSystem.s_CanvasTopologyVersion);
            Assert.Equal(anyHierBefore, CanvasSystem.s_AnyCanvasHierarchyVersion);

            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            Assert.Single(overlayDraws);
            Assert.Single(camDraws);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits);
            Assert.Equal(0, CanvasSystem.s_Tier2Hits);
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);
        }

        [Fact]
        public void HierarchyMutationsAndReparenting_InvalidateOnlyAffectedCanvases()
        {
            var mat = CreateUiMaterial("HierIso");
            var quad = CreateQuadMesh(10f, 10f);

            var canvasA = CreateCanvas("CanvasA", RenderMode.ScreenSpaceOverlay, sortingOrder: 0);
            var canvasB = CreateCanvas("CanvasB", RenderMode.ScreenSpaceOverlay, sortingOrder: 1);
            var canvasC = CreateCanvas("CanvasC", RenderMode.ScreenSpaceOverlay, sortingOrder: 2);

            var panelA1 = new GameObject("PanelA1", typeof(RectTransform));
            panelA1.transform.SetParent(canvasA.transform, false);
            var panelA2 = new GameObject("PanelA2", typeof(RectTransform));
            panelA2.transform.SetParent(canvasA.transform, false);

            var (goA0, rtA0, crA0) = AddUiElement("A0", panelA1.transform, quad, mat, new Vector2(5f, 0f));
            var (goA1, _, crA1) = AddUiElement("A1", panelA1.transform, quad, mat, new Vector2(15f, 0f));
            var (_, _, crB0) = AddUiElement("B0", canvasB.transform, quad, mat, new Vector2(25f, 0f));
            var (_, _, crC0) = AddUiElement("C0", canvasC.transform, quad, mat, new Vector2(35f, 0f));

            var draws = new List<FrameBuilder.DrawItem>(8);
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(4, draws.Count);
            Assert.Equal(0, crA0.absoluteDepth);
            Assert.Equal(1, crA1.absoluteDepth);
            Assert.Equal(0, crB0.absoluteDepth);
            Assert.Equal(0, crC0.absoluteDepth);

            // 1. Toggle SetActive inside CanvasA -> only CanvasA walks Tier-3 & depths; B & C hit Tier-1.
            goA1.SetActive(false);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits);
            Assert.Equal(0, CanvasSystem.s_Tier2Hits);
            Assert.Equal(1, CanvasSystem.s_Tier3Walks);
            Assert.Equal(1, CanvasSystem.s_DepthCanvasWalks);
            Assert.Equal(-1, crA1.absoluteDepth);
            Assert.Equal(0, crA0.absoluteDepth);

            // 2. Intra-canvas reparenting (panelA1 -> panelA2 inside CanvasA) keeps topology version intact and B/C on Tier-1.
            int topoBeforeIntra = CanvasSystem.s_CanvasTopologyVersion;
            goA0.transform.SetParent(panelA2.transform, false);
            Assert.Equal(topoBeforeIntra, CanvasSystem.s_CanvasTopologyVersion);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits);
            Assert.Equal(1, CanvasSystem.s_Tier3Walks);
            Assert.Equal(1, CanvasSystem.s_DepthCanvasWalks);

            // 3. Cross-canvas reparenting (A0 from CanvasA -> CanvasB) invalidates A & B, NOT C!
            goA0.transform.SetParent(canvasB.transform, false);
            Assert.Equal(-1, crA0.absoluteDepth); // immediately released on canvas change
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(1, CanvasSystem.s_Tier1Hits);   // CanvasC untouched!
            Assert.Equal(2, CanvasSystem.s_Tier3Walks);  // CanvasA + CanvasB
            Assert.Equal(2, CanvasSystem.s_DepthCanvasWalks);
            Assert.Equal(0, crB0.absoluteDepth);
            Assert.Equal(1, crA0.absoluteDepth);

            // 4. Subsequent RectTransform & CanvasRenderer mutations on moved A0 dirty CanvasB (NOT CanvasA or CanvasC)!
            rtA0.anchoredPosition = new Vector2(222f, 0f);
            crA0.SetColor(new Color(0.5f, 0.5f, 1f, 1f));
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits); // CanvasA + CanvasC hit Tier-1!
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // CanvasB hits Tier-2!
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);
        }

        [Fact]
        public void NestedCanvases_NonOverridingAndOverrideSortingIsolationAndDepthParity()
        {
            var mat = CreateUiMaterial("Nested");
            var quad = CreateQuadMesh(10f, 10f);

            var root = CreateCanvas("Root", RenderMode.ScreenSpaceOverlay, sortingOrder: 0);
            var siblingRoot = CreateCanvas("SiblingRoot", RenderMode.ScreenSpaceOverlay, sortingOrder: 1);
            AddUiElement("SibItem", siblingRoot.transform, quad, mat);

            var (_, _, r0) = AddUiElement("R0", root.transform, quad, mat);

            // Non-overriding nested canvas
            var nonOverGo = new GameObject("NonOver", typeof(RectTransform));
            nonOverGo.transform.SetParent(root.transform, false);
            var nonOverCanvas = nonOverGo.AddComponent<Canvas>();
            nonOverCanvas.overrideSorting = false;
            var (_, nonOverRt, nonOverCr) = AddUiElement("NonOverItem", nonOverGo.transform, quad, mat);

            // Overriding nested canvas inside a plain container RectTransform (does not add relativeDepth to Root,
            // but moving Container still moves OverCanvas's world transform)
            var containerGo = new GameObject("Container", typeof(RectTransform));
            containerGo.transform.SetParent(root.transform, false);
            var containerRt = (RectTransform)containerGo.transform;

            var overGo = new GameObject("OverCanvas", typeof(RectTransform));
            overGo.transform.SetParent(containerGo.transform, false);
            var overCanvas = overGo.AddComponent<Canvas>();
            overCanvas.overrideSorting = true;
            overCanvas.sortingOrder = 5;
            var (_, overItemRt, overCr) = AddUiElement("OverItem", overGo.transform, quad, mat);

            // Non-overriding holder canvas containing an overriding nested canvas (Unity 6000.0: holder takes
            // 1 relativeDepth in Root iff deepOver numbers at least one renderer).
            var holderGo = new GameObject("HolderCanvas", typeof(RectTransform));
            holderGo.transform.SetParent(root.transform, false);
            var holderCanvas = holderGo.AddComponent<Canvas>();
            holderCanvas.overrideSorting = false;
            var deepOverGo = new GameObject("DeepOverCanvas", typeof(RectTransform));
            deepOverGo.transform.SetParent(holderGo.transform, false);
            var deepOverCanvas = deepOverGo.AddComponent<Canvas>();
            deepOverCanvas.overrideSorting = true;
            deepOverCanvas.sortingOrder = 6;
            var (deepItemGo, _, deepCr) = AddUiElement("DeepItem", deepOverGo.transform, quad, mat);

            var (_, _, r1) = AddUiElement("R1", root.transform, quad, mat);

            var draws = new List<FrameBuilder.DrawItem>(8);
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(6, draws.Count);
            Assert.Equal((0, 0), (r0.absoluteDepth, r0.relativeDepth));
            Assert.Equal((1, 0), (nonOverCr.absoluteDepth, nonOverCr.relativeDepth));
            Assert.Equal((0, 0), (overCr.absoluteDepth, overCr.relativeDepth));
            Assert.Equal((0, 0), (deepCr.absoluteDepth, deepCr.relativeDepth));
            // R1 relativeDepth: r0 (0), nonOver (1), holderCanvas (2, because deepOver is non-empty) => R1 is (2, 3)
            Assert.Equal((2, 3), (r1.absoluteDepth, r1.relativeDepth));

            // 1. Mutating RectTransform in non-overriding nested canvas hits Tier-2 on Root ONLY;
            //    OverCanvas, DeepOverCanvas & SiblingRoot all hit Tier-1.
            nonOverRt.anchoredPosition = new Vector2(44f, 0f);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(6, draws.Count);
            Assert.Equal(3, CanvasSystem.s_Tier1Hits); // OverCanvas + DeepOverCanvas + SiblingRoot
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // Root
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);

            // 2. Mutating RectTransform in overrideSorting nested canvas hits Tier-2 on OverCanvas ONLY;
            //    Root, DeepOverCanvas & SiblingRoot all hit Tier-1!
            overItemRt.anchoredPosition = new Vector2(77f, 0f);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(6, draws.Count);
            Assert.Equal(3, CanvasSystem.s_Tier1Hits); // Root + DeepOverCanvas + SiblingRoot
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // OverCanvas
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);

            // 3. Deactivating DeepOverCanvas's sole child flips HolderCanvas from non-empty to empty:
            //    Root's draw cache STILL hits Tier-1, while UpdateDepths propagates to Root so R1 relativeDepth updates (3 -> 2)!
            deepItemGo.SetActive(false);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(5, draws.Count);
            Assert.Equal(3, CanvasSystem.s_Tier1Hits); // Root + OverCanvas + SiblingRoot all stay Tier-1!
            Assert.Equal(1, CanvasSystem.s_Tier3Walks); // DeepOverCanvas only
            Assert.Equal(2, CanvasSystem.s_DepthCanvasWalks); // DeepOverCanvas + Root (due to non-empty -> empty flip), NOT OverCanvas or SiblingRoot!
            Assert.Equal((2, 2), (r1.absoluteDepth, r1.relativeDepth));

            // Reactivating restores R1 relativeDepth to 3!
            deepItemGo.SetActive(true);
            CanvasSystem.UpdateDepths();
            Assert.Equal((2, 3), (r1.absoluteDepth, r1.relativeDepth));
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(6, draws.Count);

            // 4. Moving Container (parent RectTransform in Root above OverCanvas) updates OverCanvas's drawn geometry too!
            float beforeOverX = PreparedMesh(overCr).vertices[0].x;
            containerRt.anchoredPosition = new Vector2(300f, 0f);
            draws.Clear();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(6, draws.Count);
            float afterOverX = PreparedMesh(overCr).vertices[0].x;
            Assert.Equal(beforeOverX + 300f, afterOverX, 2);

            // 5. Reordering HolderCanvas's sibling index under Root updates Root's relativeDepth!
            int relBeforeReorder = r1.relativeDepth;
            holderGo.transform.SetAsLastSibling(); // now after R1
            CanvasSystem.UpdateDepths();
            Assert.Equal(relBeforeReorder - 1, r1.relativeDepth);
        }

        [Fact]
        public void WorldSpaceAncestorTransformMovement_UpdatesModelDistanceAndFrustum_WithoutBustingSiblings()
        {
            var mat = CreateUiMaterial("WsAncestor");
            var quad = CreateQuadMesh(2f, 2f);
            var cam = CreateCamera("Cam", new Vector3(0f, 0f, -10f));
            var ctx = MakeCamCtx(cam);

            var hud = CreateCanvas("Hud", RenderMode.ScreenSpaceOverlay);
            AddUiElement("HudItem", hud.transform, quad, mat);

            // Non-UI parent Transform -> WorldSpace Canvas A
            var moverParent = Track(new GameObject("MoverParent"));
            moverParent.transform.position = new Vector3(0f, 0f, 15f);
            var wsAGo = new GameObject("WsA", typeof(RectTransform));
            wsAGo.transform.SetParent(moverParent.transform, false);
            var wsA = wsAGo.AddComponent<Canvas>();
            wsA.renderMode = RenderMode.WorldSpace;
            AddUiElement("WsAItem", wsA.transform, quad, mat);

            // Static sibling WorldSpace Canvas B
            var staticParent = Track(new GameObject("StaticParent"));
            staticParent.transform.position = new Vector3(0f, 0f, 20f);
            var wsBGo = new GameObject("WsB", typeof(RectTransform));
            wsBGo.transform.SetParent(staticParent.transform, false);
            var wsB = wsBGo.AddComponent<Canvas>();
            wsB.renderMode = RenderMode.WorldSpace;
            AddUiElement("WsBItem", wsB.transform, quad, mat);

            var overlayDraws = new List<FrameBuilder.DrawItem>(4);
            var camDraws = new List<FrameBuilder.DrawItem>(4);

            // Warmup
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Equal(2, camDraws.Count);
            float distABefore = camDraws[1].Distance; // WsA at z=15 (closer than WsB at z=20)
            Vector3 modelPosABefore = camDraws[1].Model.GetColumn(3);
            Assert.Equal(15f, modelPosABefore.z, 2);

            // 1. Move MoverParent deeper in Z (still in frustum): WsA updates Model & Distance; Hud & WsB hit Tier-1!
            moverParent.transform.position = new Vector3(0f, 0f, 45f);
            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            Assert.Single(overlayDraws);
            Assert.Equal(2, camDraws.Count);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits); // Hud + WsB
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // WsA
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            // WsA is now farther (z=45) than WsB (z=20), so WsA sorts first in camDraws[0]
            Vector3 modelPosAAfter = camDraws[0].Model.GetColumn(3);
            Assert.Equal(45f, modelPosAAfter.z, 2);
            Assert.True(camDraws[0].Distance > distABefore + 25f);

            // 2. Move MoverParent outside frustum -> rebuilt once at out-of-frustum bounds, then culled on next frame.
            moverParent.transform.position = new Vector3(10000f, 0f, 45f);
            camDraws.Clear();
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            camDraws.Clear();
            ResetCounters();
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Single(camDraws); // only WsB!
            Assert.Equal(1, CanvasSystem.s_Tier1Hits); // WsB hit Tier-1, WsA frustum-culled before CollectCanvasDraws!

            // 3. Move MoverParent BACK into frustum -> HasValidCullBounds invalidates, WsA immediately reappears!
            moverParent.transform.position = new Vector3(0f, 0f, 12f);
            camDraws.Clear();
            ResetCounters();
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Equal(2, camDraws.Count);
            Assert.Equal(1, CanvasSystem.s_Tier1Hits); // WsB still Tier-1!
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // WsA rebuilt via Tier-2!
        }

        [Fact]
        public void PooledCreatureParentSetActive_UpdatesDescendantCanvas_WithoutBustingHudOrSiblingCanvases()
        {
            var mat = CreateUiMaterial("PoolToggle");
            var quad = CreateQuadMesh(2f, 2f);
            var cam = CreateCamera("Cam", new Vector3(0f, 0f, -10f));
            var ctx = MakeCamCtx(cam);

            var hud = CreateCanvas("Hud", RenderMode.ScreenSpaceOverlay);
            AddUiElement("HudItem", hud.transform, quad, mat);

            const int PoolCount = 20;
            var creatures = new GameObject[PoolCount];
            var creatureCrs = new CanvasRenderer[PoolCount];
            for (int i = 0; i < PoolCount; i++)
            {
                var creature = Track(new GameObject($"Creature_{i:D2}"));
                creature.transform.position = new Vector3((i % 5) - 2f, (i / 5) - 2f, 15f);
                var wsGo = new GameObject("HealthCanvas", typeof(RectTransform));
                wsGo.transform.SetParent(creature.transform, false);
                var ws = wsGo.AddComponent<Canvas>();
                ws.renderMode = RenderMode.WorldSpace;
                var (_, _, cr) = AddUiElement("Fill", ws.transform, quad, mat);
                creatures[i] = creature;
                creatureCrs[i] = cr;
            }

            var overlayDraws = new List<FrameBuilder.DrawItem>(4);
            var camDraws = new List<FrameBuilder.DrawItem>(32);

            // Warmup
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            Assert.Single(overlayDraws);
            Assert.Equal(PoolCount, camDraws.Count);
            Assert.Equal(0, creatureCrs[0].absoluteDepth);

            // Deactivate pooled creature 0 via its non-UI root GameObject!
            creatures[0].SetActive(false);
            Assert.Equal(-1, creatureCrs[0].absoluteDepth);

            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            Assert.Single(overlayDraws);
            Assert.Equal(PoolCount - 1, camDraws.Count);
            // HUD + all 19 remaining WorldSpace Canvases hit Tier-1 with 0 depth walks!
            Assert.Equal(1 + (PoolCount - 1), CanvasSystem.s_Tier1Hits);
            Assert.Equal(0, CanvasSystem.s_Tier2Hits);
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);

            // Reactivate pooled creature 0!
            creatures[0].SetActive(true);
            ResetCounters();
            overlayDraws.Clear();
            camDraws.Clear();
            CanvasSystem.DriveRootRects();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
            CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);

            Assert.Single(overlayDraws);
            Assert.Equal(PoolCount, camDraws.Count);
            Assert.Equal(0, creatureCrs[0].absoluteDepth);
            // HUD + 19 untouched creatures stay Tier-1; only creature 0 walks Tier-3 & depths!
            Assert.Equal(1 + (PoolCount - 1), CanvasSystem.s_Tier1Hits);
            Assert.Equal(0, CanvasSystem.s_Tier2Hits);
            Assert.Equal(1, CanvasSystem.s_Tier3Walks);
            Assert.Equal(1, CanvasSystem.s_DepthCanvasWalks);
        }

        [Fact]
        public void AddAndDestroyCanvasMidHierarchy_RebindsRectAndRendererOwnersCleanly()
        {
            var mat = CreateUiMaterial("MidHierarchy");
            var quad = CreateQuadMesh(10f, 10f);

            var root = CreateCanvas("Root", RenderMode.ScreenSpaceOverlay, sortingOrder: 0);
            var sibling = CreateCanvas("Sibling", RenderMode.ScreenSpaceOverlay, sortingOrder: 1);
            AddUiElement("SibItem", sibling.transform, quad, mat);

            var (_, _, rootItemCr) = AddUiElement("RootItem", root.transform, quad, mat);
            var midGo = new GameObject("MidHolder", typeof(RectTransform));
            midGo.transform.SetParent(root.transform, false);
            var (_, childRt, childCr) = AddUiElement("ChildItem", midGo.transform, quad, mat, new Vector2(10f, 0f));

            var draws = new List<FrameBuilder.DrawItem>(4);
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal((0, 0), (rootItemCr.absoluteDepth, rootItemCr.relativeDepth));
            Assert.Equal((1, 1), (childCr.absoluteDepth, childCr.relativeDepth));

            // Add an overrideSorting Canvas mid-hierarchy!
            var addedCanvas = midGo.AddComponent<Canvas>();
            addedCanvas.overrideSorting = true;
            addedCanvas.sortingOrder = 10;
            Assert.Equal((-1, -1), (childCr.absoluteDepth, childCr.relativeDepth));

            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(1, CanvasSystem.s_Tier1Hits); // Sibling untouched!
            Assert.Equal(2, CanvasSystem.s_Tier3Walks); // Root + addedCanvas
            Assert.Equal((0, 0), (childCr.absoluteDepth, childCr.relativeDepth));
            Assert.Equal(10, draws[2].SortingOrder);

            // Mutating childRt and childCr must now dirty addedCanvas ONLY (Root & Sibling stay Tier-1)!
            childRt.anchoredPosition = new Vector2(180f, 0f);
            childCr.SetColor(new Color(0.2f, 0.8f, 0.2f, 1f));
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(2, CanvasSystem.s_Tier1Hits); // Root + Sibling!
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // addedCanvas!
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.Equal(0, CanvasSystem.s_DepthCanvasWalks);
            Assert.True(PreparedMesh(childCr).vertices[0].x > 150f);

            // DestroyImmediate(addedCanvas) mid-hierarchy restores ownership to Root!
            Object.DestroyImmediate(addedCanvas);
            Assert.Equal((-1, -1), (childCr.absoluteDepth, childCr.relativeDepth));

            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(1, CanvasSystem.s_Tier1Hits); // Sibling still untouched!
            Assert.Equal(1, CanvasSystem.s_Tier3Walks); // Root rebuilt
            Assert.Equal((1, 1), (childCr.absoluteDepth, childCr.relativeDepth));

            // Subsequent mutation on childRt/childCr now dirties Root ONLY (Sibling stays Tier-1)!
            childRt.anchoredPosition = new Vector2(260f, 0f);
            ResetCounters();
            draws.Clear();
            CanvasSystem.UpdateDepths();
            CanvasSystem.Instance.CollectOverlayDraws(draws);
            Assert.Equal(3, draws.Count);
            Assert.Equal(1, CanvasSystem.s_Tier1Hits); // Sibling!
            Assert.Equal(1, CanvasSystem.s_Tier2Hits); // Root!
            Assert.Equal(0, CanvasSystem.s_Tier3Walks);
            Assert.True(PreparedMesh(childCr).vertices[0].x > 200f);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static long MeasureAlloc(Action<int> step, int warmup, int iterations)
        {
            for (int i = 0; i < 2; i++) { GC.Collect(); GC.WaitForPendingFinalizers(); }
            for (int i = 0; i < warmup; i++) step(i);
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) step(warmup + i);
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        [Fact]
        public void ZeroAlloc_AnimatedHudAndNonUiToggleWith50WorldSpaceCanvases()
        {
            var mat = CreateUiMaterial("ZeroAlloc50");
            var quad = CreateQuadMesh(2f, 2f);
            var cam = CreateCamera("Cam", new Vector3(0f, 0f, -10f));
            var ctx = MakeCamCtx(cam);

            var hud = CreateCanvas("Hud", RenderMode.ScreenSpaceOverlay);
            var (_, animRt, animCr) = AddUiElement("Anim", hud.transform, quad, mat);
            for (int i = 0; i < 15; i++)
                AddUiElement($"Static_{i}", hud.transform, quad, mat, new Vector2(i * 10f, 0f));

            for (int i = 0; i < 50; i++)
            {
                var ws = CreateCanvas($"Ws_{i:D2}", RenderMode.WorldSpace);
                ws.transform.position = new Vector3((i % 10) - 5f, (i / 10) - 2.5f, 15f);
                AddUiElement("Bar", ws.transform, quad, mat);
            }

            var nonUiProp = Track(new GameObject("NonUiProp"));
            var overlayDraws = new List<FrameBuilder.DrawItem>(32);
            var camDraws = new List<FrameBuilder.DrawItem>(64);

            long bytes = MeasureAlloc(f =>
            {
                animRt.anchoredPosition = new Vector2(MathF.Sin(f * 0.2f) * 20f, 0f);
                animCr.SetColor(new Color(1f, 0.9f, 0.9f, 0.5f + 0.4f * MathF.Sin(f * 0.1f)));
                nonUiProp.SetActive((f & 1) == 0);
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                overlayDraws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(overlayDraws);
                camDraws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctx, camDraws);
            }, warmup: 5, iterations: 50);

            Assert.Equal(0L, bytes);
            Assert.Equal(16, overlayDraws.Count);
            Assert.Equal(50, camDraws.Count);
        }
    }
}
