using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.EditorTools;
using UnityEditor.TerrainTools;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TerrainUtils;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection(CollectibleContexts.Name)]
    public sealed class EditorTerrainToolsStaticTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();
        readonly RenderPipelineAsset m_PrevDefaultRp;
        readonly Object m_PrevSelection;

        public EditorTerrainToolsStaticTests()
        {
            m_PrevDefaultRp = GraphicsSettings.defaultRenderPipeline;
            m_PrevSelection = Selection.activeObject;
        }

        public void Dispose()
        {
            GraphicsSettings.defaultRenderPipeline = m_PrevDefaultRp;
            Selection.activeObject = m_PrevSelection;
            UnityEditorInternal.SpriteMaskUtility.ClearDomainState();
            PaintDetailsToolUtility.ClearDomainState();
            for (int i = m_Created.Count - 1; i >= 0; i--)
                if (m_Created[i] != null) Object.DestroyImmediate(m_Created[i]);
        }

        T Track<T>(T obj) where T : Object
        {
            m_Created.Add(obj);
            return obj;
        }

        Terrain MakeTerrain(string name, Vector3 pos, int groupId, bool autoConnect)
        {
            var go = Track(new GameObject(name));
            go.transform.position = pos;
            var td = Track(new TerrainData());
            td.heightmapResolution = 33;
            td.size = new Vector3(100f, 50f, 100f);
            var t = go.AddComponent<Terrain>();
            t.terrainData = td;
            t.groupingID = groupId;
            t.allowAutoConnect = autoConnect;
            return t;
        }

        sealed class TestLegacyTool : TerrainPaintTool<TestLegacyTool>
        {
            public override string GetName() => "TestLegacy";
            public override string GetDescription() => "DescLegacy";
        }

        sealed class TestOverlayTool : TerrainPaintToolWithOverlays<TestOverlayTool>
        {
            public int EnterCalls;
            public int ExitCalls;
            public override string GetName() => "TestOverlay";
            public override string GetDescription() => "DescOverlay";
            public override void OnEnterToolMode() => EnterCalls++;
            public override void OnExitToolMode() => ExitCalls++;
        }

        sealed class MinimalOverlayIface : ITerrainPaintToolWithOverlays
        {
            public string OnIcon => "on.png";
            public string OffIcon => "off.png";
            public string GetName() => "Min";
            public string GetDescription() => "MinDesc";
            public void OnEnable() { }
            public void OnDisable() { }
            public void OnEnterToolMode() { }
            public void OnExitToolMode() { }
            public void OnSceneGUI(Terrain terrain, IOnSceneGUI editContext) { }
            public void OnRenderBrushPreview(Terrain terrain, IOnSceneGUI editContext) { }
            public void OnInspectorGUI(Terrain terrain, IOnInspectorGUI editContext) { }
            public void OnInspectorGUI(Terrain terrain, IOnInspectorGUI editContext, bool overlays) { }
            public void OnToolSettingsGUI(Terrain terrain, IOnInspectorGUI editContext) { }
            public void OnToolSettingsGUI(Terrain terrain, IOnInspectorGUI editContext, bool overlays) { }
            public bool OnPaint(Terrain terrain, IOnPaint editContext) => false;
        }

        sealed class TestRpAsset : RenderPipelineAsset<TestRp>
        {
            public Material DefaultMat;
            public Material TerrainMat;
            public Shader DefaultSh;
            public Shader DetailLitSh;
            public override Material defaultMaterial => DefaultMat;
            public override Material defaultTerrainMaterial => TerrainMat;
            public override Shader defaultShader => DefaultSh;
            public override Shader terrainDetailLitShader => DetailLitSh;
            protected override RenderPipeline CreatePipeline() => new TestRp();
        }

        sealed class TestRp : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

        [Fact]
        public void SpriteMaskUtility_And_TerrainUtility_Internals_WorkOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            Assert.False(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true);
            Assert.True(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(false);
            Assert.False(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);

            Assert.False(TerrainUtility.ValidTerrainsExist());
            Assert.Null(TerrainUtility.CollectTerrains(true));
            Assert.Null(TerrainUtility.CollectTerrains(false));
            TerrainUtility.ClearConnectivity();

            var t0 = MakeTerrain("T0", new Vector3(0, 0, 0), 0, true);
            var t1 = MakeTerrain("T1", new Vector3(100, 0, 0), 0, true);
            var tManual = MakeTerrain("TManual", new Vector3(200, 0, 0), 0, false);
            var tGroup5 = MakeTerrain("TG5", new Vector3(0, 0, 0), 5, true);

            Assert.True(TerrainUtility.ValidTerrainsExist());
            t0.SetNeighbors(null, null, t1, null);
            tManual.SetNeighbors(t1, null, null, null);
            TerrainUtility.ClearConnectivity();
            Assert.Null(t0.rightNeighbor);
            Assert.Same(t1, tManual.leftNeighbor);

            var autoGroups = TerrainUtility.CollectTerrains(true);
            Assert.NotNull(autoGroups);
            Assert.Equal(2, autoGroups.Count);
            Assert.Equal(2, autoGroups[0].terrainTiles.Count);
            Assert.Single(autoGroups[5].terrainTiles);

            var allGroups = TerrainUtility.CollectTerrains(false);
            Assert.NotNull(allGroups);
            Assert.Equal(3, allGroups[0].terrainTiles.Count);
            Assert.Same(tManual, allGroups[0].GetTerrain(2, 0));
        }

        [Fact]
        public void TerrainPaintTool_BrushesOverlay_And_DetailsTreesUtilities_MatchMeasuredBehavior()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            // ITerrainPaintToolWithOverlays defaults
            ITerrainPaintToolWithOverlays minIface = new MinimalOverlayIface();
            Assert.Equal(0, minIface.IconIndex);
            Assert.Equal(TerrainCategory.CustomBrushes, minIface.Category);
            Assert.False(minIface.HasBrushMask);
            Assert.False(minIface.HasBrushAttributes);
            Assert.False(minIface.HasToolSettings);

            // Legacy TerrainPaintTool<T>
            var legacy = Track(ScriptableSingleton<TestLegacyTool>.instance);
            Assert.Equal("TestLegacy", legacy.GetName());
            Assert.False(legacy.OnPaint(null, null));

            // Overlay tool base
            var overlay = Track(ScriptableObject.CreateInstance<TestOverlayTool>());
            Assert.Equal("TerrainOverlays/CustomBrushes_On.png", overlay.OnIcon);
            Assert.Equal("TerrainOverlays/CustomBrushes.png", overlay.OffIcon);
            Assert.Equal(0, overlay.IconIndex);
            Assert.Equal(TerrainCategory.CustomBrushes, overlay.Category);
            Assert.False(overlay.HasToolSettings);
            Assert.False(overlay.HasBrushMask);
            Assert.False(overlay.HasBrushAttributes);
            Assert.False(overlay.OnPaint(null, null));

            overlay.OnActivated();
            Assert.Equal(1, overlay.EnterCalls);
            overlay.OnWillBeDeactivated();
            Assert.Equal(1, overlay.ExitCalls);

            var t1 = MakeTerrain("P1", Vector3.zero, 0, true);
            var t2 = MakeTerrain("P2", new Vector3(100, 0, 0), 0, true);
            var plainGo = Track(new GameObject("Plain"));

            // OnToolGUI null throws NRE (after clearing Terrain); SceneView returns cleanly when no active TerrainInspector
            overlay.Terrain = t1;
            Assert.Throws<NullReferenceException>(() => overlay.OnToolGUI(null));
            Assert.Null(overlay.Terrain);

            var sv = Track(ScriptableObject.CreateInstance<SceneView>());
            overlay.Terrain = t1;
            overlay.OnToolGUI(sv);
            Assert.Null(overlay.Terrain);

            // BrushesOverlay
            Selection.activeObject = null;
            Assert.False(BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = plainGo;
            Assert.False(BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = t1.gameObject;
            Assert.True(BrushesOverlay.IsSelectedObjectTerrain());

            TerrainPaintToolWithOverlaysBase toolRef = overlay;
            Assert.True(BrushesOverlay.IsToolValid(ref toolRef));
            Assert.Same(t1, overlay.Terrain);

            // PaintDetailsToolUtility
            var texA = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "TexA" });
            var texB = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "TexB" });
            var dp0 = new DetailPrototype { prototypeTexture = texA };
            var dp1 = new DetailPrototype { prototypeTexture = texB };
            t1.terrainData.detailPrototypes = new[] { dp0, dp1 };
            t2.terrainData.detailPrototypes = new[] { new DetailPrototype(dp1) };

            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -1));
            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 2));
            Assert.Throws<IndexOutOfRangeException>(() => PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -2));
            Assert.Equal(1, PaintDetailsToolUtility.FindDetailPrototype(t1, t1, 1));
            Assert.Equal(0, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 1));
            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 0));

            int copiedDetail = PaintDetailsToolUtility.CopyDetailPrototype(t2, t1, 0);
            Assert.Equal(1, copiedDetail);
            Assert.Equal(2, t2.terrainData.detailPrototypes.Length);
            Assert.NotSame(t1.terrainData.detailPrototypes[0], t2.terrainData.detailPrototypes[1]);

            t1.terrainData.SetDetailResolution(64, 16);
            t1.terrainData.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            Assert.Equal(4096, PaintDetailsToolUtility.GetMaxDetailInstancesPerPatch(t1.terrainData));

            var icons = PaintDetailsToolUtility.LoadDetailIcons(new[] { dp0, new DetailPrototype() });
            Assert.Equal(2, icons.Length);
            Assert.Equal("TexA", icons[0].text);
            Assert.Same(texA, icons[0].image);
            Assert.Equal("Missing", icons[1].text);
            Assert.Null(icons[1].image);

            // PaintDetailsToolUtility.DrawClampedDetailPatchGUI + ClampedDetailPatchesGUI guards
            PaintDetailsToolUtility.DrawClampedDetailPatchGUI(-1, null, Vector2.zero, t1, null);
            Assert.Throws<NullReferenceException>(() =>
                PaintDetailsToolUtility.DrawClampedDetailPatchGUI(0, new List<Vector4>(), Vector2.zero, t1, null));
            bool prevWarnings = AnnotationWindow.ShowTerrainDebugWarnings;
            try
            {
                AnnotationWindow.ShowTerrainDebugWarnings = false;
                Assert.Equal(-1, PaintDetailsToolUtility.ClampedDetailPatchesGUI(t1, out var mmOff, out var posOff));
                Assert.Equal(Vector2.zero, mmOff);
                Assert.Null(posOff);
                AnnotationWindow.ShowTerrainDebugWarnings = true;
                Assert.Throws<NullReferenceException>(() => PaintDetailsToolUtility.ClampedDetailPatchesGUI(t1, out _, out _));
            }
            finally
            {
                AnnotationWindow.ShowTerrainDebugWarnings = prevWarnings;
            }

            // TerrainEditorUtility + PaintTreesUtils + TerrainInspectorUtil
            var mat = Track(new Material(Shader.Find("Hidden/InternalErrorShader")));
            var lodGo = Track(new GameObject("LodTree"));
            var lodGroup = lodGo.AddComponent<LODGroup>();
            var lodChild = new GameObject("LodChild");
            lodChild.transform.SetParent(lodGo.transform, false);
            var mesh = Track(new Mesh());
            mesh.vertices = new[] { new Vector3(-1, 0, -2), new Vector3(1, 0, -2), new Vector3(1, 4, 2), new Vector3(-1, 4, 2) };
            mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            mesh.RecalculateBounds();
            lodChild.AddComponent<MeshFilter>().sharedMesh = mesh;
            var cmr = lodChild.AddComponent<MeshRenderer>();
            cmr.sharedMaterial = mat;
            lodGroup.SetLODs(new[] { new LOD(0.1f, new Renderer[] { cmr }) });

            var childOnlyGo = Track(new GameObject("ChildOnly"));
            var childMeshGo = new GameObject("Sub");
            childMeshGo.transform.SetParent(childOnlyGo.transform, false);
            childMeshGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            childMeshGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

            var scaledGo = Track(new GameObject("ScaledTree"));
            scaledGo.transform.localScale = new Vector3(2f, 3f, 2f);
            scaledGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            scaledGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

            var rotGo = Track(new GameObject("RotTree"));
            rotGo.transform.localRotation = Quaternion.Euler(0f, 90f, 0f);
            rotGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            rotGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

            var offsetLodGo = Track(new GameObject("OffsetLodTree"));
            offsetLodGo.transform.localScale = new Vector3(2f, 1f, 1f);
            var offsetLg = offsetLodGo.AddComponent<LODGroup>();
            var offsetChild = new GameObject("OffsetChild");
            offsetChild.transform.SetParent(offsetLodGo.transform, false);
            offsetChild.transform.localPosition = new Vector3(5f, 0f, 0f);
            offsetChild.transform.localScale = new Vector3(1f, 2f, 1f);
            offsetChild.AddComponent<MeshFilter>().sharedMesh = mesh;
            var offsetMr = offsetChild.AddComponent<MeshRenderer>();
            offsetMr.sharedMaterial = mat;
            offsetLg.SetLODs(new[] { new LOD(0.1f, new Renderer[] { offsetMr }) });

            var twoChildLodGo = Track(new GameObject("TwoChildLodTree"));
            var twoLg = twoChildLodGo.AddComponent<LODGroup>();
            var tcA = new GameObject("TC_A");
            tcA.transform.SetParent(twoChildLodGo.transform, false);
            tcA.transform.localPosition = new Vector3(-2f, 0f, 0f);
            tcA.AddComponent<MeshFilter>().sharedMesh = mesh;
            var tcMrA = tcA.AddComponent<MeshRenderer>();
            tcMrA.sharedMaterial = mat;
            var tcB = new GameObject("TC_B");
            tcB.transform.SetParent(twoChildLodGo.transform, false);
            tcB.transform.localPosition = new Vector3(2f, 0f, 0f);
            tcB.AddComponent<MeshFilter>().sharedMesh = mesh;
            var tcMrB = tcB.AddComponent<MeshRenderer>();
            tcMrB.sharedMaterial = mat;
            twoLg.SetLODs(new[] { new LOD(0.1f, new Renderer[] { tcMrA, tcMrB }) });

            var disabledGo = Track(new GameObject("DisabledMrTree"));
            disabledGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            var disabledMr = disabledGo.AddComponent<MeshRenderer>();
            disabledMr.sharedMaterial = mat;
            disabledMr.enabled = false;

            var noMatGo = Track(new GameObject("NoMatTree"));
            noMatGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            noMatGo.AddComponent<MeshRenderer>().sharedMaterials = Array.Empty<Material>();

            var mutGo = Track(new GameObject("MutTree"));
            mutGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            mutGo.AddComponent<MeshRenderer>().sharedMaterial = mat;

            var nullThenMat1Go = Track(new GameObject("NullThenMat1Sub"));
            nullThenMat1Go.AddComponent<MeshFilter>().sharedMesh = mesh;
            nullThenMat1Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { null, mat };

            var matThenNull1Go = Track(new GameObject("MatThenNull1Sub"));
            matThenNull1Go.AddComponent<MeshFilter>().sharedMesh = mesh;
            matThenNull1Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat, null };

            var twoSubMesh = Track(new Mesh());
            twoSubMesh.vertices = new[] { new Vector3(-1, 0, -2), new Vector3(1, 0, -2), new Vector3(1, 4, 2), new Vector3(-1, 4, 2) };
            twoSubMesh.subMeshCount = 2;
            twoSubMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
            twoSubMesh.SetTriangles(new[] { 0, 2, 3 }, 1);
            twoSubMesh.RecalculateBounds();

            var nullThenMat2Go = Track(new GameObject("NullThenMat2Sub"));
            nullThenMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
            nullThenMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { null, mat };

            var oneMat2Go = Track(new GameObject("OneMat2Sub"));
            oneMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
            oneMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat };

            var twoMat2Go = Track(new GameObject("TwoMat2Sub"));
            twoMat2Go.AddComponent<MeshFilter>().sharedMesh = twoSubMesh;
            twoMat2Go.AddComponent<MeshRenderer>().sharedMaterials = new Material[] { mat, mat };

            Assert.False(TerrainEditorUtility.IsLODTreePrototype(null));
            Assert.False(TerrainEditorUtility.IsLODTreePrototype(plainGo));
            Assert.True(TerrainEditorUtility.IsLODTreePrototype(lodGo));

            t1.terrainData.treePrototypes = new[]
            {
                new TreePrototype { prefab = null },
                new TreePrototype { prefab = plainGo },
                new TreePrototype { prefab = lodGo },
                new TreePrototype { prefab = childOnlyGo },
                new TreePrototype { prefab = scaledGo },
                new TreePrototype { prefab = rotGo },
                new TreePrototype { prefab = offsetLodGo },
                new TreePrototype { prefab = twoChildLodGo },
                new TreePrototype { prefab = disabledGo },
                new TreePrototype { prefab = noMatGo },
                new TreePrototype { prefab = mutGo },
                new TreePrototype { prefab = nullThenMat1Go },
                new TreePrototype { prefab = matThenNull1Go },
                new TreePrototype { prefab = nullThenMat2Go },
                new TreePrototype { prefab = oneMat2Go },
                new TreePrototype { prefab = twoMat2Go },
            };
            Assert.Equal(16, TerrainInspectorUtil.GetPrototypeCount(t1.terrainData));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 0));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 1));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 2));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 3));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 4));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 5));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 6));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 7));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 8));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 9));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 11));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 12));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 13));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 14));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 15));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, -1));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 99));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 0).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 3).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 9).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 11).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 12).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 13).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, -1).x));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 2));
            Assert.Equal(new Vector3(2f, 6f, 4f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 4));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 5));
            Assert.Equal(new Vector3(2f, 4f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 6));
            Assert.Equal(new Vector3(3f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 7));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 8));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 14));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 15));

            // Bounds are snapshotted on treePrototypes assignment and RefreshPrototypes(), not live-mutated
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 10));
            mutGo.transform.localScale = new Vector3(5f, 5f, 5f);
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 10));
            t1.terrainData.RefreshPrototypes();
            Assert.Equal(new Vector3(5f, 10f, 10f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 10));

            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, -1));
            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, 16));
            Assert.True(PaintTreesUtils.ValidateTreePrototype(t1, 2));
            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, 3));

            int copiedTree = PaintTreesUtils.CopyTreePrototype(t2, t1, 2);
            Assert.Equal(0, copiedTree);
            Assert.Equal(0, PaintTreesUtils.FindTreePrototype(t2, t1, 2));
            PaintTreesUtils.PlaceTree(t1, 2, new Vector3(0.25f, 0f, 0.75f), Color.red, 1.5f, 1.2f, 0.5f);
            Assert.Equal(1, t1.terrainData.treeInstanceCount);

            TerrainEditorUtility.RemoveTree(t1, 0);
            Assert.Equal(15, t1.terrainData.treePrototypes.Length);
            Assert.Equal(new Vector3(5f, 10f, 10f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 9));
            TerrainEditorUtility.RemoveDetail(t1, 0);
            Assert.Single(t1.terrainData.detailPrototypes);

            // EditorGUILayout.PowerSlider records s_LastRect
            var prevEvent = Event.current;
            Event.current = new Event { type = EventType.Layout };
            GUIUtility.BeginGUI(0, 77, 0);
            try
            {
                EditorGUILayout.s_LastRect = default;
                float ps = EditorGUILayout.PowerSlider("P", 0.5f, 0f, 1f, 2f);
                Assert.Equal(0.5f, ps);
                Assert.True(EditorGUILayout.s_LastRect.height > 0f);
            }
            finally
            {
                GUIUtility.EndGUI(0);
                Event.current = prevEvent;
            }
        }

        [Fact]
        public void GraphicsSettings_And_ShaderUtil_HasTangentChannel_WorkOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            GraphicsSettings.defaultRenderPipeline = null;
            Assert.Null(GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain));
            Assert.Null(GraphicsSettings.GetDefaultShader(DefaultShaderType.Default));

            var rp = Track(ScriptableObject.CreateInstance<TestRpAsset>());
            var mat = Track(new Material(Shader.Find("Hidden/InternalErrorShader")));
            var sh = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/NoTan\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; };\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            var shTan = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Tan\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }\nENDCG } } }", false));
            var shTan0 = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Tan0\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; float4 t : TANGENT0; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }\nENDCG } } }", false));
            var shV2fTan = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/V2fTan\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; };\nstruct v2f { float4 p : SV_POSITION; float4 t : TANGENT; };\nv2f vert(a v) { v2f o; o.p = v.v; o.t = 0; return o; }\nENDCG } } }", false));
            var shUnusedTan = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/UnusedTan\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct unused_s { float4 t : TANGENT; };\nstruct a { float4 v : POSITION; };\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            var shStringTan = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/String : TANGENT\" { Properties { _A (\"appdata_full\", Float) = 0 } SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; };\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            var shIf0 = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/If0\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION;\n#if 0\nfloat4 t : TANGENT;\n#endif\n};\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            var shFeature = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Feat\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\n#pragma shader_feature _NORMALMAP\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }\nENDCG } } }", false));
            var shDeadInput = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Dead\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            var shInclude = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Inc\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\n#include \"UnityCG.cginc\"\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }\nENDCG } } }", false));
            var shMultiSub = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/MultiSub\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }\nENDCG } } SubShader { Pass { CGPROGRAM\n#pragma vertex vert\nstruct a { float4 v : POSITION; };\nfloat4 vert(a v) : SV_POSITION { return v.v; }\nENDCG } } }", false));
            rp.DefaultMat = mat;
            rp.TerrainMat = mat;
            rp.DefaultSh = sh;
            rp.DetailLitSh = shTan;
            GraphicsSettings.defaultRenderPipeline = rp;

            Assert.Same(mat, GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Default));
            Assert.Same(mat, GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain));
            Assert.Throws<NotImplementedException>(() => GraphicsSettings.GetDefaultMaterial((DefaultMaterialType)999));
            Assert.Same(sh, GraphicsSettings.GetDefaultShader(DefaultShaderType.Default));
            Assert.Same(shTan, GraphicsSettings.GetDefaultShader(DefaultShaderType.TerrainDetailLit));
            Assert.Throws<NotImplementedException>(() => GraphicsSettings.GetDefaultShader((DefaultShaderType)999));

            Assert.Throws<ArgumentNullException>(() => ShaderUtil.HasTangentChannel(null));
            Assert.False(ShaderUtil.HasTangentChannel(sh));
            Assert.True(ShaderUtil.HasTangentChannel(shTan));
            Assert.True(ShaderUtil.HasTangentChannel(shTan0));
            Assert.False(ShaderUtil.HasTangentChannel(shV2fTan));
            Assert.False(ShaderUtil.HasTangentChannel(shUnusedTan));
            Assert.False(ShaderUtil.HasTangentChannel(shStringTan));

            Assert.Null(ShaderLab.HasTangentChannel("#include \"UnityCG.cginc\"\n#pragma vertex vert\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nfloat4 vert(a v) : SV_POSITION { return v.v + v.t; }", isPassProgram: true));
            Assert.Null(ShaderLab.HasTangentChannel("#if 0\nfloat4 t : TANGENT;\n#endif\n#pragma vertex vert\nfloat4 vert(float4 v : POSITION) : SV_POSITION { return v; }", isPassProgram: true));

            var capturedLogs = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new LogCapture(capturedLogs);
            try
            {
                foreach (var ambiguous in new[] { shIf0, shFeature, shDeadInput, shInclude, shMultiSub })
                {
                    capturedLogs.Clear();
                    Stubs.Forget("ShaderUtil.HasTangentChannel of a shader Unbound cannot read");
                    Assert.False(ShaderUtil.HasTangentChannel(ambiguous));
                    Assert.Contains(capturedLogs, l => l.Contains("ShaderUtil.HasTangentChannel of a shader Unbound cannot read"));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void DomainReload_ClearsSpriteMaskAndPaintDetailsStaticState()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true);
            PaintDetailsToolUtility.s_ShowTooManyDetailText = true;
            Assert.True(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            Assert.True(PaintDetailsToolUtility.s_ShowTooManyDetailText);

            GameDomain.Load(Array.Empty<GameAssembly>(), facadeDir: null, collectible: true);
            Assert.True(EditStartupDomainReload.Reload());

            Assert.False(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            Assert.False(PaintDetailsToolUtility.s_ShowTooManyDetailText);
        }

        sealed class LogCapture : ILogHandler
        {
            readonly List<string> m_Lines;
            public LogCapture(List<string> lines) => m_Lines = lines;
            public void LogException(Exception exception, Object context) => m_Lines.Add(exception.Message);
            public void LogFormat(LogType logType, Object context, string format, params object[] args) => m_Lines.Add(string.Format(format, args));
        }

        [Fact]
        public void GetClampedDetailPatches_And_AnnotationWindow_MatchUnity6000()
        {
            if (!Compat.EditorTerrainToolsStaticMeasured) return;

            var tex = Track(new Texture2D(4, 4));
            var mat = Track(new Material(Shader.Find("Hidden/InternalErrorShader")));
            var mesh1000 = Track(new Mesh { name = "M1000" });
            var verts = new Vector3[1000];
            var uvs = new Vector2[1000];
            for (int i = 0; i < 1000; i++)
                verts[i] = new Vector3((i % 2) * 0.5f - 0.25f, i == 0 ? -0.5f : (i == 1 ? 2.5f : 0.5f), 0f);
            mesh1000.vertices = verts;
            mesh1000.uv = uvs;
            mesh1000.triangles = new[] { 0, 1, 2 };
            mesh1000.RecalculateBounds();
            var prefab1000 = Track(new GameObject("P1000"));
            prefab1000.AddComponent<MeshFilter>().sharedMesh = mesh1000;
            prefab1000.AddComponent<MeshRenderer>().sharedMaterial = mat;

            static void Fill(TerrainData td, int layer, int px, int py, int perPatch, int total)
            {
                var map = td.GetDetailLayer(0, 0, td.detailWidth, td.detailHeight, layer);
                int rem = total;
                for (int ly = 0; ly < perPatch; ly++)
                    for (int lx = 0; lx < perPatch; lx++)
                    {
                        int c = Math.Min(16, rem);
                        map[py * perPatch + ly, px * perPatch + lx] = c;
                        rem -= c;
                    }
                td.SetDetailLayer(0, 0, layer, map);
            }

            // InstanceCountMode exact 65536 vs 65540, renderMode separation, mesh vs instanced, ordering
            var td = Track(new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) });
            int d0 = EditorUtility.GetDirtyCount(td);
            td.SetDetailResolution(128, 64);
            int d1 = EditorUtility.GetDirtyCount(td);
            td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            int d2 = EditorUtility.GetDirtyCount(td);
            td.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true },
                new DetailPrototype { prototypeTexture = tex, renderMode = DetailRenderMode.GrassBillboard, useDensityScaling = true },
                new DetailPrototype { prototype = prefab1000, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, useDensityScaling = true },
                new DetailPrototype { prototype = prefab1000, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = true, useDensityScaling = true },
            };
            int d3 = EditorUtility.GetDirtyCount(td);
            Fill(td, 0, 0, 0, 64, 16384);
            int d4 = EditorUtility.GetDirtyCount(td);
            Assert.True(d1 > d0 && d2 > d1 && d3 > d2 && d4 > d3);
            Assert.Empty(td.GetClampedDetailPatches(1f));

            Fill(td, 0, 0, 0, 64, 16385);
            Assert.Equal(new[] { new Vector2Int(0, 0) }, td.GetClampedDetailPatches(1f));
            Assert.Empty(td.GetClampedDetailPatches(0f));
            Assert.Empty(td.GetClampedDetailPatches(-1f));

            // Grass 16384 + GrassBillboard 16384 stay separate; GrassBillboard 16385 clamps
            Fill(td, 0, 0, 0, 64, 16384);
            Fill(td, 1, 0, 0, 64, 16384);
            Assert.Empty(td.GetClampedDetailPatches(1f));
            Fill(td, 1, 0, 0, 64, 16385);
            Assert.Equal(new[] { new Vector2Int(0, 0) }, td.GetClampedDetailPatches(1f));

            // Non-instanced 1000-vert mesh (65 vs 66) vs instanced mesh (1000)
            Fill(td, 0, 0, 0, 64, 0);
            Fill(td, 1, 0, 0, 64, 0);
            Fill(td, 2, 1, 0, 64, 65);
            Assert.Empty(td.GetClampedDetailPatches(1f));
            Fill(td, 2, 1, 0, 64, 66);
            Fill(td, 3, 0, 1, 64, 1000);
            Fill(td, 0, 1, 1, 64, 16385);
            Assert.Equal(new[] { new Vector2Int(1, 0), new Vector2Int(1, 1) }, td.GetClampedDetailPatches(1f));

            // CoverageMode checks value != 0 without keep filtering
            var covTd = Track(new TerrainData { size = new Vector3(1000, 10, 1000) });
            covTd.SetDetailResolution(16, 16);
            covTd.SetDetailScatterMode(DetailScatterMode.CoverageMode);
            covTd.detailPrototypes = new[]
            {
                new DetailPrototype { prototypeTexture = tex, renderMode = DetailRenderMode.Grass, useDensityScaling = true, minWidth = 1f, maxWidth = 1f, density = 1f },
            };
            var map1 = new int[16, 16];
            for (int y = 0; y < 16; y++)
                for (int x = 0; x < 16; x++)
                    map1[y, x] = 1;
            covTd.SetDetailLayer(0, 0, 0, map1);
            Assert.Empty(covTd.GetClampedDetailPatches(0.1280394f));
            Assert.Equal(new[] { new Vector2Int(0, 0) }, covTd.GetClampedDetailPatches(0.1280396f));

            // Holes reduce count below threshold + dirty count on SetHoles, RemoveDetailPrototype, size, heightmapResolution
            var holeTd = Track(new TerrainData { heightmapResolution = 33, size = new Vector3(100, 10, 100) });
            holeTd.SetDetailResolution(64, 64);
            holeTd.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            holeTd.detailPrototypes = new[] { new DetailPrototype { prototypeTexture = tex, renderMode = DetailRenderMode.Grass, holeEdgePadding = 0f, minWidth = 1f, maxWidth = 1f } };
            Fill(holeTd, 0, 0, 0, 64, 16400);
            Assert.Equal(new[] { new Vector2Int(0, 0) }, holeTd.GetClampedDetailPatches(1f));
            int dh0 = EditorUtility.GetDirtyCount(holeTd);
            holeTd.SetHoles(0, 0, new bool[16, 32]);
            int dh1 = EditorUtility.GetDirtyCount(holeTd);
            Assert.Empty(holeTd.GetClampedDetailPatches(1f));
            holeTd.RemoveDetailPrototype(0);
            int dh2 = EditorUtility.GetDirtyCount(holeTd);
            holeTd.size = new Vector3(200, 20, 200);
            int dh3 = EditorUtility.GetDirtyCount(holeTd);
            holeTd.heightmapResolution = 65;
            int dh4 = EditorUtility.GetDirtyCount(holeTd);
            Assert.True(dh1 > dh0 && dh2 > dh1 && dh3 > dh2 && dh4 > dh3);

            // Non-instanced cylinder mesh uses vertex XZ radius (1.0), not AABB diagonal (1.4142)
            var cyl = Track(new Mesh { name = "Cyl1000" });
            var cylVerts = new Vector3[1000];
            var cylUvs = new Vector2[1000];
            for (int i = 0; i < 1000; i++)
            {
                float a = (i % 16) * (Mathf.PI * 2f / 16f);
                cylVerts[i] = new Vector3(Mathf.Cos(a), i % 2, Mathf.Sin(a));
            }
            cyl.vertices = cylVerts;
            cyl.uv = cylUvs;
            cyl.triangles = new[] { 0, 1, 2 };
            cyl.RecalculateBounds();
            var cylGo = Track(new GameObject("PCyl"));
            cylGo.AddComponent<MeshFilter>().sharedMesh = cyl;
            cylGo.AddComponent<MeshRenderer>().sharedMaterial = mat;
            var cylTd = Track(new TerrainData { heightmapResolution = 129, size = new Vector3(100, 10, 100) });
            cylTd.SetDetailResolution(64, 64);
            cylTd.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            cylTd.SetHoles(0, 4, new bool[1, 128]);
            var cylMap = new int[64, 64];
            cylMap[0, 10] = 16; cylMap[0, 11] = 16; cylMap[0, 12] = 16; cylMap[0, 13] = 16; cylMap[0, 14] = 2;
            cylTd.detailPrototypes = new[] { new DetailPrototype { prototype = cylGo, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.6f } };
            cylTd.SetDetailLayer(0, 0, 0, cylMap);
            Assert.Equal(new[] { new Vector2Int(0, 0) }, cylTd.GetClampedDetailPatches(1f));
            cylTd.detailPrototypes = new[] { new DetailPrototype { prototype = cylGo, usePrototypeMesh = true, renderMode = DetailRenderMode.VertexLit, useInstancing = false, minWidth = 1f, maxWidth = 1f, holeEdgePadding = 1.8f } };
            Assert.Empty(cylTd.GetClampedDetailPatches(1f));

            // AnnotationWindow.ShowTerrainDebugWarnings persists via SavedBool("Terrain.ShowDebugWarnings", true)
            // while constructing AnnotationWindow still reports Stubs.NotImplemented.
            Stubs.Forget("UnityEditor.AnnotationWindow.ctor");
            var aw = Track(ScriptableObject.CreateInstance<AnnotationWindow>());
            Assert.NotNull(aw);
            Assert.Contains(Stubs.HitReport(), kv => kv.Key == "UnityEditor.AnnotationWindow.ctor" && kv.Value > 0);

            bool prevWarn = AnnotationWindow.ShowTerrainDebugWarnings;
            try
            {
                AnnotationWindow.ShowTerrainDebugWarnings = false;
                Assert.False(AnnotationWindow.ShowTerrainDebugWarnings);
                Assert.False(EditorPrefs.GetBool("Terrain.ShowDebugWarnings", true));
                AnnotationWindow.ShowTerrainDebugWarnings = true;
                Assert.True(AnnotationWindow.ShowTerrainDebugWarnings);
                Assert.True(EditorPrefs.GetBool("Terrain.ShowDebugWarnings", false));
            }
            finally
            {
                AnnotationWindow.ShowTerrainDebugWarnings = prevWarn;
            }
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented_And_DomainReloadClearIsQuiet()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.EditorTerrainToolsStaticMeasured);

            static int HitsOf(string key)
            {
                foreach (var kv in Stubs.HitReport())
                    if (kv.Key == key) return kv.Value;
                return 0;
            }

            string[] keys =
            {
                "UnityEditorInternal.SpriteMaskUtility.EnableDebugMode",
                "UnityEngine.TerrainUtils.TerrainUtility.ValidTerrainsExist",
                "UnityEngine.Rendering.GraphicsSettings.GetDefaultMaterial",
                "UnityEditor.ShaderUtil.HasTangentChannel",
                "UnityEditor.TerrainTools.BrushesOverlay.IsSelectedObjectTerrain",
                "UnityEditor.TerrainTools.PaintDetailsToolUtility.ResetDetailsUtilityData",
                "UnityEditor.TerrainTools.PaintDetailsToolUtility.ClampedDetailPatchesGUI",
                "UnityEditor.TerrainTools.PaintDetailsToolUtility.DrawClampedDetailPatchGUI",
                "UnityEditor.AnnotationWindow.ShowTerrainDebugWarnings",
                "UnityEngine.TerrainData.GetClampedDetailPatches",
                "UnityEditor.TerrainTools.TerrainInspectorUtility.TerrainShaderValidationGUI",
                "UnityEditor.TerrainEditorUtility.IsLODTreePrototype",
            };
            foreach (var k in keys) Stubs.Forget(k);

            GameDomain.Load(Array.Empty<GameAssembly>(), facadeDir: null, collectible: true);
            Assert.True(EditStartupDomainReload.Reload());
            Assert.Equal(0, HitsOf("UnityEditor.TerrainTools.PaintDetailsToolUtility.ResetDetailsUtilityData"));
            Assert.Equal(0, HitsOf("UnityEditor.AnnotationWindow.ShowTerrainDebugWarnings"));
            Assert.Equal(0, HitsOf("UnityEditorInternal.SpriteMaskUtility.EnableDebugMode"));

            var td = Track(new TerrainData());
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true);
            _ = TerrainUtility.ValidTerrainsExist();
            _ = GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain);
            _ = ShaderUtil.HasTangentChannel(null);
            _ = BrushesOverlay.IsSelectedObjectTerrain();
            PaintDetailsToolUtility.ResetDetailsUtilityData();
            _ = PaintDetailsToolUtility.ClampedDetailPatchesGUI(null, out _, out _);
            PaintDetailsToolUtility.DrawClampedDetailPatchGUI(-1, null, Vector2.zero, null, null);
            _ = AnnotationWindow.ShowTerrainDebugWarnings;
            Assert.True(HitsOf("UnityEditor.AnnotationWindow.ShowTerrainDebugWarnings") > 0);
            Stubs.Forget("UnityEditor.AnnotationWindow.ShowTerrainDebugWarnings");
            AnnotationWindow.ShowTerrainDebugWarnings = false;
            int dirtyBefore = EditorUtility.GetDirtyCount(td);
            td.size = new Vector3(50, 10, 50);
            td.SetDetailResolution(16, 16);
            td.SetDetailScatterMode(DetailScatterMode.CoverageMode);
            td.SetHoles(0, 0, new bool[1, 1]);
            Assert.Equal(dirtyBefore, EditorUtility.GetDirtyCount(td));
            _ = td.GetClampedDetailPatches(1f);
            TerrainInspectorUtility.TerrainShaderValidationGUI(null);
            _ = TerrainEditorUtility.IsLODTreePrototype(null);

            foreach (var k in keys)
                Assert.True(HitsOf(k) > 0, $"Expected Stubs.NotImplemented hit for {k} on unmeasured release");
        }
    }
}
